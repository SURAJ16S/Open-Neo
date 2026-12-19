//! The tool-call lifecycle (master plan §22): validate → permission → execute with timeout →
//! audit → wrap result as untrusted. Never panics or returns `Err` to the agent: failures
//! become text the model can read and self-correct from (§6.2 "Self-correction").

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use neo_core::{EventBus, NeoEvent, Tier};
use neo_security::{AuditLog, Decision, NewAuditEntry, PermissionPolicy, wrap_untrusted};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Registry, ToolCtx, ToolError, ToolOutput, schema};

/// Max characters of tool output that reach the model.
const RESULT_BUDGET: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    Approved { remember: bool },
    Denied,
}

/// Asks the human. The CLI prompts on stdin; the desktop app shows a confirmation card.
#[async_trait]
pub trait Confirmer: Send + Sync {
    /// `ask_once`: a yes may be remembered for this scope (tier 2).
    async fn confirm(&self, tool: &str, tier: Tier, summary: &str, ask_once: bool) -> Approval;

    /// Same, with the reason the card is showing (which Settings category governs it, and
    /// whether untrusted content forced it). Cards use this to point at the right setting.
    async fn confirm_why(
        &self,
        tool: &str,
        tier: Tier,
        summary: &str,
        ask_once: bool,
        _why: &ConfirmWhy,
    ) -> Approval {
        self.confirm(tool, tier, summary, ask_once).await
    }
}

/// Why a confirmation card is shown.
#[derive(Debug, Clone, Default)]
pub struct ConfirmWhy {
    /// The Settings category (id, label) that governs this action, if any.
    pub group: Option<(&'static str, &'static str)>,
    /// Setting that category to "Always allow" would be accepted.
    pub can_allow: bool,
    /// The turn contains web or screen text, so Neo asks no matter what Settings say.
    pub untrusted: bool,
}

/// Approves nothing. Safe default for headless runs.
pub struct DenyAll;
#[async_trait]
impl Confirmer for DenyAll {
    async fn confirm(&self, _: &str, _: Tier, _: &str, _: bool) -> Approval {
        Approval::Denied
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolRun {
    pub ok: bool,
    /// Canonical tool name (after resolving `files_search` → `files.search`).
    pub tool: String,
    /// Short summary for UI and logs.
    pub summary: String,
    /// What goes back into the model's context.
    pub for_model: String,
    /// Output carried external content: later actions this turn need confirmation.
    pub untrusted: bool,
    /// The tool's structured result (for code, such as the path of a document).
    pub data: Value,
}

pub struct Executor {
    registry: Registry,
    policy: Mutex<PermissionPolicy>,
    audit: Mutex<AuditLog>,
    confirmer: Arc<dyn Confirmer>,
    ctx: ToolCtx,
    bus: EventBus,
    actions: crate::ActionsSwitch,
    /// A tool the user approved for a while (dictation), until it is ended.
    running: Mutex<Option<String>>,
}

impl Executor {
    pub fn new(
        registry: Registry,
        audit: AuditLog,
        confirmer: Arc<dyn Confirmer>,
        ctx: ToolCtx,
        bus: EventBus,
    ) -> Self {
        Self {
            registry,
            policy: Mutex::new(PermissionPolicy::new()),
            audit: Mutex::new(audit),
            confirmer,
            ctx,
            bus,
            actions: crate::ActionsSwitch::always_on(),
            running: Mutex::new(None),
        }
    }

    /// Put tools behind the user's Actions switch (the default is always on).
    pub fn with_actions(mut self, actions: crate::ActionsSwitch) -> Self {
        self.actions = actions;
        self
    }

    pub fn actions(&self) -> &crate::ActionsSwitch {
        &self.actions
    }

    /// Let one tool run without asking again: the user just approved the whole activity.
    /// `None` ends it. Blocking it in Settings still wins.
    pub fn keep_running(&self, tool: Option<&str>) {
        *self.running.lock().unwrap() = tool.map(str::to_string);
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn ctx(&self) -> &ToolCtx {
        &self.ctx
    }

    pub fn policy(&self) -> std::sync::MutexGuard<'_, PermissionPolicy> {
        self.policy.lock().unwrap()
    }

    pub fn verify_audit(&self) -> Result<usize, neo_security::AuditError> {
        self.audit.lock().unwrap().verify()
    }

    pub async fn run(
        &self,
        name: &str,
        args: Value,
        untrusted_context: bool,
        task_id: Option<&str>,
    ) -> ToolRun {
        let id = Uuid::new_v4();
        let Some(tool) = self.registry.get(name) else {
            let known: Vec<String> = self
                .registry
                .specs()
                .map(|s| crate::llm_name(&s.name))
                .collect();
            return self.fail(
                name,
                format!("unknown tool `{name}`; available: {}", known.join(", ")),
            );
        };
        let spec = tool.spec().clone();
        let args_preview = preview(&args);
        self.bus.emit(NeoEvent::ToolStart {
            id,
            name: spec.name.clone(),
            args_preview,
        });

        // 0. The user's Actions switch: off means only read-only tools run. Still audited.
        if !self.actions.allows(spec.tier) {
            return self.finish(
                id,
                &spec.name,
                spec.tier,
                &args,
                Err(ToolError::Denied(crate::ACTIONS_OFF_REPLY.into())),
                "actions_off",
                task_id,
            );
        }

        // 1. Validate.
        if let Err(e) = schema::validate(&spec.schema, &args) {
            return self.finish(
                id,
                &spec.name,
                spec.tier,
                &args,
                Err(ToolError::InvalidArgs(e)),
                "auto",
                task_id,
            );
        }

        let args = match tool.prepare(args.clone(), &self.ctx).await {
            Ok(a) => a,
            Err(e) => {
                return self.finish(id, &spec.name, spec.tier, &args, Err(e), "auto", task_id);
            }
        };

        // 2. Permission.
        let scope = spec.name.clone();
        let mut decision = self
            .policy()
            .decide(&spec.name, spec.tier, &scope, untrusted_context);
        // The user's per-capability choice from Settings (Allow / Ask / Block).
        let mut by_settings = false;
        if let Some((group, mode)) =
            crate::permissions::mode_for(&self.ctx.data_dir, &spec.name, &args)
        {
            use crate::permissions::Mode;
            match mode {
                Mode::Block => {
                    let err = ToolError::Denied(format!(
                        "{} is turned off in Neo's Settings (Permissions)",
                        group.label
                    ));
                    return self.finish(
                        id,
                        &spec.name,
                        spec.tier,
                        &args,
                        Err(err),
                        "blocked_in_settings",
                        task_id,
                    );
                }
                // Never lifts a denial, and never skips the check when the request came from
                // untrusted content (a web page telling Neo to use the camera).
                Mode::Allow if decision != Decision::Deny && !untrusted_context => {
                    decision = Decision::Allow;
                    by_settings = true;
                }
                Mode::Ask if decision == Decision::Allow => decision = Decision::Confirm,
                _ => {}
            }
        }
        let ongoing = self.running.lock().unwrap().as_deref() == Some(spec.name.as_str());
        let approved_by = match decision {
            Decision::AskOnce | Decision::Confirm if ongoing && !untrusted_context => "user",
            Decision::Allow if by_settings => "settings",
            Decision::Allow => "auto",
            Decision::Deny => {
                let err = ToolError::Denied(format!("`{}` is not permitted", spec.name));
                return self.finish(
                    id,
                    &spec.name,
                    spec.tier,
                    &args,
                    Err(err),
                    "denied",
                    task_id,
                );
            }
            Decision::AskOnce | Decision::Confirm => {
                let summary = tool
                    .ask(&args)
                    .unwrap_or_else(|| format!("{} {}", spec.name, preview(&args)));
                self.bus.emit(NeoEvent::ConfirmRequest {
                    id,
                    tier: spec.tier,
                    summary: summary.clone(),
                    expires_ms: 30_000,
                });
                let grp = crate::permissions::group_of(&spec.name, &args);
                let why = ConfirmWhy {
                    group: grp.map(|g| (g.id, g.label)),
                    can_allow: grp
                        .is_some_and(|g| g.modes.contains(&crate::permissions::Mode::Allow)),
                    untrusted: untrusted_context && spec.tier > Tier::Benign,
                };
                match self
                    .confirmer
                    .confirm_why(
                        &spec.name,
                        spec.tier,
                        &summary,
                        decision == Decision::AskOnce,
                        &why,
                    )
                    .await
                {
                    Approval::Approved { remember } => {
                        if remember && decision == Decision::AskOnce {
                            self.policy().remember_approval(scope);
                        }
                        "user"
                    }
                    Approval::Denied => {
                        let err = ToolError::Denied("the user declined".into());
                        return self.finish(
                            id,
                            &spec.name,
                            spec.tier,
                            &args,
                            Err(err),
                            "declined",
                            task_id,
                        );
                    }
                }
            }
        };

        // 3. Execute with timeout.
        let result = match tokio::time::timeout(
            Duration::from_millis(spec.timeout_ms),
            tool.call(args.clone(), &self.ctx),
        )
        .await
        {
            Ok(r) => r,
            Err(_) => Err(ToolError::Timeout(spec.timeout_ms)),
        };
        self.finish(
            id,
            &spec.name,
            spec.tier,
            &args,
            result,
            approved_by,
            task_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(
        &self,
        id: Uuid,
        tool: &str,
        tier: Tier,
        args: &Value,
        result: Result<ToolOutput, ToolError>,
        approved_by: &str,
        task_id: Option<&str>,
    ) -> ToolRun {
        let (ok, summary, undo, untrusted) = match &result {
            Ok(o) => (true, o.summary.clone(), o.undo.clone(), o.untrusted),
            Err(e) => (false, e.to_string(), None, false),
        };
        // 4. Audit. An audit failure is reported but must not hide the action's outcome.
        let audit = self.audit.lock().unwrap().append(NewAuditEntry {
            task_id: task_id.map(str::to_string),
            tool: tool.to_string(),
            args: args.clone(),
            tier,
            ok,
            result_summary: summary.clone(),
            approved_by: approved_by.to_string(),
            undo_receipt: undo,
        });
        if let Err(e) = audit {
            tracing::error!("audit append failed: {e}");
        }
        self.bus.emit(NeoEvent::ToolEnd {
            id,
            ok,
            summary: summary.clone(),
        });

        let data = result.as_ref().map(|o| o.data.clone()).unwrap_or_default();
        // 5. Wrap for the model.
        let for_model = match result {
            Ok(o) => {
                let mut body = o.summary;
                if !o.data.is_null() {
                    body.push('\n');
                    body.push_str(&o.data.to_string());
                }
                wrap_untrusted(tool, &body, RESULT_BUDGET)
            }
            Err(e) => format!("<tool_error tool=\"{tool}\">{e}</tool_error>"),
        };
        ToolRun {
            ok,
            tool: tool.to_string(),
            summary,
            for_model,
            untrusted,
            data,
        }
    }

    fn fail(&self, name: &str, msg: String) -> ToolRun {
        ToolRun {
            ok: false,
            tool: name.to_string(),
            summary: msg.clone(),
            for_model: format!("<tool_error tool=\"{name}\">{msg}</tool_error>"),
            untrusted: false,
            data: Value::Null,
        }
    }

    /// Reverse the most recent undoable action that hasn't been undone yet.
    pub async fn undo_last(&self) -> Result<String, String> {
        let entries = self
            .audit
            .lock()
            .unwrap()
            .entries()
            .map_err(|e| e.to_string())?;
        let undone: Vec<&str> = entries
            .iter()
            .filter(|e| e.tool == "undo")
            .filter_map(|e| e.args["of"].as_str())
            .collect();
        let target = entries
            .iter()
            .rev()
            .find(|e| e.ok && e.undo_receipt.is_some() && !undone.contains(&e.id.as_str()))
            .ok_or("nothing to undo")?;
        let tool = self
            .registry
            .get(&target.tool)
            .ok_or_else(|| format!("tool `{}` is no longer available", target.tool))?;
        let receipt = target.undo_receipt.clone().unwrap_or_default();
        let result = tool.undo(&receipt, &self.ctx).await;
        let ok = result.is_ok();
        let summary = match &result {
            Ok(()) => format!("undid {}", target.tool),
            Err(e) => format!("undo of {} failed: {e}", target.tool),
        };
        let _ = self.audit.lock().unwrap().append(NewAuditEntry {
            task_id: None,
            tool: "undo".into(),
            args: json!({ "of": target.id, "tool": target.tool }),
            tier: target.tier,
            ok,
            result_summary: summary.clone(),
            approved_by: "user".into(),
            undo_receipt: None,
        });
        if ok { Ok(summary) } else { Err(summary) }
    }
}

fn preview(args: &Value) -> String {
    let s = args.to_string();
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tool, ToolResult, ToolSpec};

    struct Echo(ToolSpec);
    #[async_trait]
    impl Tool for Echo {
        fn spec(&self) -> &ToolSpec {
            &self.0
        }
        async fn call(&self, args: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
            if args["sleep"].as_bool() == Some(true) {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            Ok(ToolOutput {
                summary: format!("echo {}", args["text"]),
                undo: Some(json!({"t": 1})),
                ..ToolOutput::text("")
            })
        }
        async fn undo(&self, _: &Value, _: &ToolCtx) -> ToolResult<()> {
            Ok(())
        }
    }

    struct Scripted(Approval, Mutex<u32>, Mutex<Option<ConfirmWhy>>);
    #[async_trait]
    impl Confirmer for Scripted {
        async fn confirm(&self, _: &str, _: Tier, _: &str, _: bool) -> Approval {
            *self.1.lock().unwrap() += 1;
            self.0
        }
        async fn confirm_why(
            &self,
            t: &str,
            tier: Tier,
            s: &str,
            o: bool,
            why: &ConfirmWhy,
        ) -> Approval {
            *self.2.lock().unwrap() = Some(why.clone());
            self.confirm(t, tier, s, o).await
        }
    }

    fn exec(tier: Tier, approval: Approval) -> (Executor, Arc<Scripted>, tempfile::TempDir) {
        exec_named("echo.say", tier, approval)
    }

    fn exec_named(
        name: &str,
        tier: Tier,
        approval: Approval,
    ) -> (Executor, Arc<Scripted>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = Registry::new();
        reg.register(Arc::new(Echo(ToolSpec {
            name: name.into(),
            description: "echo".into(),
            tier,
            timeout_ms: 100,
            undoable: true,
            schema: json!({"type":"object","properties":{"text":{"type":"string"},"sleep":{"type":"boolean"}},"required":["text"]}),
            examples: vec![],
        })));
        let confirmer = Arc::new(Scripted(approval, Mutex::new(0), Mutex::new(None)));
        let ctx = ToolCtx {
            data_dir: dir.path().into(),
            fs_read_roots: vec![],
            dry_run: true,
        };
        let audit = AuditLog::open(dir.path().join("audit.jsonl")).unwrap();
        (
            Executor::new(reg, audit, confirmer.clone(), ctx, EventBus::default()),
            confirmer,
            dir,
        )
    }

    /// The card says which Settings category governs it, and whether untrusted text forced it.
    #[tokio::test]
    async fn card_reason_points_at_the_setting() {
        // Group on its default (Ask): the card can offer "Always allow".
        let (ex, c, _d) = exec_named("radio.set", Tier::Reversible, Approval::Denied);
        let _ = ex.run("radio_set", json!({"text": "x"}), false, None).await;
        let why = c.2.lock().unwrap().clone().expect("a card was shown");
        assert_eq!(why.group.map(|g| g.0), Some("network"));
        assert!(why.can_allow && !why.untrusted);
        // Power can never be Always allow.
        let (ex, c, _d) = exec_named("system.power", Tier::Destructive, Approval::Denied);
        let _ = ex
            .run("system_power", json!({"text": "x"}), false, None)
            .await;
        let why = c.2.lock().unwrap().clone().unwrap();
        assert_eq!(why.group.map(|g| g.0), Some("power"));
        assert!(!why.can_allow);
        // Untrusted turn: flagged, regardless of settings.
        let (ex, c, _d) = exec_named("notes.add", Tier::Reversible, Approval::Denied);
        let _ = ex.run("notes_add", json!({"text": "x"}), true, None).await;
        assert!(c.2.lock().unwrap().clone().unwrap().untrusted);
    }

    #[tokio::test]
    async fn runs_and_audits_and_wraps() {
        let (ex, c, _d) = exec(Tier::Reversible, Approval::Denied);
        let r = ex.run("echo_say", json!({"text": "hi"}), false, None).await;
        assert!(r.ok, "{r:?}");
        assert_eq!(r.tool, "echo.say");
        assert!(r.for_model.contains("trust=\"untrusted\""));
        assert_eq!(*c.1.lock().unwrap(), 0, "tier 1 must not ask");
        assert_eq!(ex.verify_audit().unwrap(), 1);
    }

    #[tokio::test]
    async fn invalid_args_rejected_before_running() {
        let (ex, _, _d) = exec(Tier::Benign, Approval::Denied);
        let r = ex.run("echo.say", json!({}), false, None).await;
        assert!(!r.ok);
        assert!(r.for_model.contains("args.text is required"));
    }

    #[tokio::test]
    async fn destructive_needs_confirmation_every_time() {
        let (ex, c, _d) = exec(Tier::Destructive, Approval::Approved { remember: true });
        assert!(
            ex.run("echo.say", json!({"text": "a"}), false, None)
                .await
                .ok
        );
        assert!(
            ex.run("echo.say", json!({"text": "b"}), false, None)
                .await
                .ok
        );
        assert_eq!(*c.1.lock().unwrap(), 2);
        let entries = ex.audit.lock().unwrap().entries().unwrap();
        assert!(entries.iter().all(|e| e.approved_by == "user"));
    }

    #[tokio::test]
    async fn declined_is_audited_and_reported() {
        let (ex, _, _d) = exec(Tier::Destructive, Approval::Denied);
        let r = ex.run("echo.say", json!({"text": "a"}), false, None).await;
        assert!(!r.ok && r.summary.contains("declined"));
        assert_eq!(
            ex.audit.lock().unwrap().entries().unwrap()[0].approved_by,
            "declined"
        );
    }

    #[tokio::test]
    async fn sensitive_ask_once_remembered() {
        let (ex, c, _d) = exec(Tier::Sensitive, Approval::Approved { remember: true });
        ex.run("echo.say", json!({"text": "a"}), false, None).await;
        ex.run("echo.say", json!({"text": "b"}), false, None).await;
        assert_eq!(*c.1.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn untrusted_context_forces_confirmation() {
        let (ex, c, _d) = exec(Tier::Reversible, Approval::Denied);
        let r = ex.run("echo.say", json!({"text": "a"}), true, None).await;
        assert!(!r.ok);
        assert_eq!(*c.1.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn timeout_is_enforced() {
        let (ex, _, _d) = exec(Tier::Benign, Approval::Denied);
        let r = ex
            .run("echo.say", json!({"text": "a", "sleep": true}), false, None)
            .await;
        assert!(!r.ok && r.summary.contains("timed out"), "{r:?}");
    }

    #[tokio::test]
    async fn unknown_tool_lists_alternatives() {
        let (ex, _, _d) = exec(Tier::Benign, Approval::Denied);
        let r = ex.run("rm_rf", json!({}), false, None).await;
        assert!(!r.ok && r.for_model.contains("echo_say"));
    }

    #[tokio::test]
    async fn undo_last_only_once() {
        let (ex, _, _d) = exec(Tier::Benign, Approval::Denied);
        ex.run("echo.say", json!({"text": "a"}), false, None).await;
        assert!(ex.undo_last().await.is_ok());
        assert_eq!(ex.undo_last().await.unwrap_err(), "nothing to undo");
        assert_eq!(ex.verify_audit().unwrap(), 2);
    }

    #[tokio::test]
    async fn actions_switch_gates_everything_above_tier_0() {
        let (e, asked, _d) = exec(Tier::Reversible, Approval::Approved { remember: false });
        let e = e.with_actions(crate::ActionsSwitch::always_on());
        e.actions().set(false).unwrap();
        let r = e.run("echo.say", json!({"text": "hi"}), false, None).await;
        assert!(!r.ok);
        assert!(r.summary.contains("Actions are off"), "{}", r.summary);
        assert_eq!(
            *asked.1.lock().unwrap(),
            0,
            "refused before any confirmation prompt"
        );
        assert_eq!(e.verify_audit().unwrap(), 1, "the refusal is audited");
        e.actions().set(true).unwrap();
        assert!(
            e.run("echo.say", json!({"text": "hi"}), false, None)
                .await
                .ok
        );
    }

    async fn go(e: &Executor, untrusted: bool) -> ToolRun {
        e.run("camera.capture", json!({"text": "x"}), untrusted, None)
            .await
    }

    #[tokio::test]
    async fn settings_decide_allow_ask_and_block() {
        use crate::permissions::set;
        // "camera.capture" is Tier 2 (asks once). Default Allow: no prompt.
        let (e, asked, d) = exec_named("camera.capture", Tier::Sensitive, Approval::Denied);
        assert!(
            go(&e, false).await.ok,
            "allowed in Settings: runs without a prompt"
        );
        assert_eq!(*asked.1.lock().unwrap(), 0);
        // Allow doesn't apply to content that came from the screen or a page.
        assert!(!go(&e, true).await.ok);
        assert_eq!(*asked.1.lock().unwrap(), 1, "untrusted context still asks");
        // Ask: a card every time (here the user declines).
        set(d.path(), "camera", "ask").unwrap();
        assert!(!go(&e, false).await.ok);
        assert_eq!(*asked.1.lock().unwrap(), 2);
        // Block: refused, no card, and the reason names Settings.
        set(d.path(), "camera", "block").unwrap();
        let r = go(&e, false).await;
        assert!(!r.ok && r.summary.contains("Settings"), "{}", r.summary);
        assert_eq!(*asked.1.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn ask_in_settings_even_prompts_for_a_read_only_tool() {
        use crate::permissions::set;
        let (e, asked, d) = exec_named(
            "screen.read",
            Tier::Benign,
            Approval::Approved { remember: false },
        );
        assert!(
            e.run("screen.read", json!({"text": "x"}), false, None)
                .await
                .ok
        );
        assert_eq!(*asked.1.lock().unwrap(), 0);
        set(d.path(), "screen", "ask").unwrap();
        assert!(
            e.run("screen.read", json!({"text": "x"}), false, None)
                .await
                .ok
        );
        assert_eq!(*asked.1.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn shutdown_can_never_skip_its_confirmation() {
        let (e, asked, d) = exec_named("system.power", Tier::Destructive, Approval::Denied);
        // Even a hand-edited settings file saying "allow" can't remove the card.
        std::fs::write(
            d.path().join("settings.json"),
            r#"{"permissions":{"power":"allow"}}"#,
        )
        .unwrap();
        assert!(
            !e.run("system.power", json!({"text": "x"}), false, None)
                .await
                .ok
        );
        assert_eq!(*asked.1.lock().unwrap(), 1);
    }
}
