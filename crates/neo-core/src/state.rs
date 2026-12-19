//! Conversation turn-taking state machine (master plan §24).
//!
//! ```text
//! Idle ─wake/PTT─► Listening ─end-of-turn─► Thinking ─first clause─► Speaking
//!                    ▲   └─timeout─► Idle      │  └─user continues─► Listening
//!                    │                         └─tool call─► Acting ─done─► Thinking
//!   Speaking ─barge-in─► Listening      Speaking ─done─► follow-up window (Listening)
//! ```
//! Pure and synchronous so it is trivially testable; the orchestrator owns timers.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum NeoState {
    #[default]
    Idle = 0,
    Listening = 1,
    Thinking = 2,
    Speaking = 3,
    Acting = 4,
    Error = 5,
}

/// Things that can happen to a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnInput {
    /// Wake word, push-to-talk, or typed input arriving.
    Wake,
    /// VAD / semantic endpointing decided the user finished.
    EndOfTurn,
    /// User kept talking after we started thinking (speculative start discarded).
    UserContinues,
    /// The first speakable clause is ready.
    FirstClause,
    /// Model requested a tool.
    ToolCall,
    /// All pending tools finished.
    ToolsDone,
    /// User spoke over Neo.
    BargeIn,
    /// Playback finished; opens the follow-up window.
    SpeechDone,
    /// Answer finished without speech (text-only mode).
    ReplyDone,
    /// No speech in the listening/follow-up window.
    Timeout,
    /// "stop", "cancel", kill switch.
    Cancel,
    Fail,
    /// Acknowledge an error and return to idle.
    Reset,
}

impl NeoState {
    /// Next state, or `None` if the input is not valid in this state (caller ignores it).
    pub fn next(self, input: TurnInput) -> Option<NeoState> {
        use NeoState::*;
        use TurnInput::*;
        Some(match (self, input) {
            (_, Cancel) => Idle,
            (Error, Reset) => Idle,
            (_, Fail) => Error,

            (Idle, Wake) => Listening,

            (Listening, EndOfTurn) => Thinking,
            (Listening, Timeout) => Idle,
            (Listening, Wake) => Listening,

            (Thinking, UserContinues) => Listening,
            (Thinking, FirstClause) => Speaking,
            (Thinking, ToolCall) => Acting,
            (Thinking, ReplyDone) => Idle,

            (Acting, ToolsDone) => Thinking,
            (Acting, ToolCall) => Acting,

            (Speaking, BargeIn) => Listening,
            (Speaking, SpeechDone) => Listening, // follow-up window
            (Speaking, ToolCall) => Acting,      // "On it" filler then act
            (Speaking, FirstClause) => Speaking,

            _ => return None,
        })
    }
}

/// Tracks the current state and records every transition (useful for tests and the debug panel).
#[derive(Debug, Default)]
pub struct TurnMachine {
    state: NeoState,
    history: Vec<(NeoState, TurnInput, NeoState)>,
}

impl TurnMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> NeoState {
        self.state
    }

    /// Apply an input. Returns the new state if it changed validly.
    pub fn apply(&mut self, input: TurnInput) -> Option<NeoState> {
        let next = self.state.next(input)?;
        self.history.push((self.state, input, next));
        self.state = next;
        Some(next)
    }

    pub fn history(&self) -> &[(NeoState, TurnInput, NeoState)] {
        &self.history
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NeoState::*;
    use TurnInput::*;

    fn run(inputs: &[TurnInput]) -> NeoState {
        let mut m = TurnMachine::new();
        for &i in inputs {
            m.apply(i);
        }
        m.state()
    }

    #[test]
    fn happy_path_spoken_answer() {
        assert_eq!(run(&[Wake, EndOfTurn, FirstClause, SpeechDone]), Listening);
        assert_eq!(
            run(&[Wake, EndOfTurn, FirstClause, SpeechDone, Timeout]),
            Idle
        );
    }

    #[test]
    fn tool_path() {
        assert_eq!(
            run(&[Wake, EndOfTurn, ToolCall, ToolsDone, FirstClause]),
            Speaking
        );
    }

    #[test]
    fn barge_in_returns_to_listening() {
        assert_eq!(run(&[Wake, EndOfTurn, FirstClause, BargeIn]), Listening);
    }

    #[test]
    fn cancel_from_anywhere_goes_idle() {
        for s in [Idle, Listening, Thinking, Speaking, Acting, Error] {
            assert_eq!(s.next(Cancel), Some(Idle));
        }
    }

    #[test]
    fn invalid_inputs_are_ignored() {
        let mut m = TurnMachine::new();
        assert_eq!(m.apply(FirstClause), None);
        assert_eq!(m.state(), Idle);
        assert!(m.history().is_empty());
    }

    #[test]
    fn user_continues_discards_speculative_think() {
        assert_eq!(run(&[Wake, EndOfTurn, UserContinues]), Listening);
    }

    #[test]
    fn error_requires_reset() {
        assert_eq!(run(&[Wake, Fail]), Error);
        assert_eq!(run(&[Wake, Fail, Wake]), Error);
        assert_eq!(run(&[Wake, Fail, Reset]), Idle);
    }
}
