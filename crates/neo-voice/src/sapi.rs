//! Offline Windows speech (System.Speech: Microsoft Speech Recognizer 8.0 + desktop voices).
//!
//! No downloads, no network: these engines ship with Windows. Quality is below the planned
//! models (Parakeet for STT, Kokoro for TTS), so this is the fallback tier, but it makes the
//! voice loop real today. Each engine runs in one long-lived PowerShell process speaking a
//! line protocol (base64 in, `OK <base64>` / `ERR <base64>` out), so start-up cost is paid once.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;

use crate::{RATE, Stt, Tts, VoiceError};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$mode = $env:NEO_SAPI_MODE
if ($mode -eq 'tts1') {
  # Windows 10/11 "OneCore" voices (George, Susan, Mark...): newer than the desktop ones.
  Add-Type -AssemblyName System.Runtime.WindowsRuntime
  $null = [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType = WindowsRuntime]
  $null = [Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType = WindowsRuntime]
  $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
  function Await($op, [Type]$t) { $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(-1) | Out-Null; $task.Result }
  $syn = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
  $v = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | Where-Object { $_.DisplayName -like ('*' + $env:NEO_SAPI_VOICE + '*') } | Select-Object -First 1
  if ($null -eq $v) { throw ('no Windows voice named ' + $env:NEO_SAPI_VOICE) }
  $syn.Voice = $v
} elseif ($mode -eq 'tts') {
  $syn = New-Object System.Speech.Synthesis.SpeechSynthesizer
  if ($env:NEO_SAPI_VOICE) { $syn.SelectVoice($env:NEO_SAPI_VOICE) }
  $syn.Rate = 1
} else {
  $rec = New-Object System.Speech.Recognition.SpeechRecognitionEngine((New-Object System.Globalization.CultureInfo($env:NEO_SAPI_CULTURE)))
  $rec.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))
  $rec.InitialSilenceTimeout = [TimeSpan]::FromSeconds(2)
  $rec.BabbleTimeout = [TimeSpan]::FromSeconds(0)
  $rec.EndSilenceTimeout = [TimeSpan]::FromMilliseconds(250)
}
[Console]::Out.WriteLine('READY'); [Console]::Out.Flush()
while ($null -ne ($line = [Console]::In.ReadLine())) {
  try {
    $bytes = [Convert]::FromBase64String($line)
    if ($mode -eq 'tts1') {
      $stream = Await ($syn.SynthesizeTextToStreamAsync([Text.Encoding]::UTF8.GetString($bytes))) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
      $size = [uint32]$stream.Size
      $reader = New-Object Windows.Storage.Streams.DataReader($stream.GetInputStreamAt(0))
      $null = Await ($reader.LoadAsync($size)) ([uint32])
      $out = New-Object byte[] $size; $reader.ReadBytes($out)
      $reader.Dispose(); $stream.Dispose()
    } elseif ($mode -eq 'tts') {
      $ms = New-Object System.IO.MemoryStream
      $syn.SetOutputToAudioStream($ms, $fmt)
      $syn.Speak([Text.Encoding]::UTF8.GetString($bytes))
      $syn.SetOutputToNull()
      $out = $ms.ToArray()
    } else {
      $ms = New-Object System.IO.MemoryStream(,$bytes)
      $rec.SetInputToAudioStream($ms, $fmt)
      $parts = @()
      # After the stream is used up, Recognize() throws "no audio input" rather than returning null.
      while ($true) {
        try { $res = $rec.Recognize() } catch { break }
        if ($null -eq $res) { break }
        $parts += $res.Text
      }
      $rec.SetInputToNull()
      $out = [Text.Encoding]::UTF8.GetBytes(($parts -join ' '))
    }
    [Console]::Out.WriteLine('OK ' + [Convert]::ToBase64String($out))
  } catch {
    [Console]::Out.WriteLine('ERR ' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($_.Exception.Message)))
  }
  [Console]::Out.Flush()
}
"#;

pub(crate) struct Bridge {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Bridge {
    fn spawn(envs: &[(&str, &str)]) -> Result<Self, VoiceError> {
        let utf16: Vec<u8> = SCRIPT.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
        ])
        .arg(B64.encode(utf16));
        for (k, v) in envs {
            cmd.env(k, v);
        }
        Self::start(cmd, Duration::from_secs(20))
    }

    /// Start any helper that speaks the line protocol (`READY`, then `OK`/`ERR` lines).
    pub(crate) fn start(mut cmd: Command, ready_within: Duration) -> Result<Self, VoiceError> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd
            .spawn()
            .map_err(|e| VoiceError::Unavailable(format!("{:?}: {e}", cmd.get_program())))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        // Wait for READY on a helper thread so a wedged engine can't hang start-up.
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut line = String::new();
            let ok = r.read_line(&mut line).is_ok() && line.trim() == "READY";
            let _ = tx.send((ok, r, line));
        });
        match rx.recv_timeout(ready_within) {
            Ok((true, stdout, _)) => Ok(Self {
                child,
                stdin,
                stdout,
            }),
            Ok((false, _, line)) => {
                let _ = child.kill();
                Err(VoiceError::Unavailable(format!(
                    "speech engine failed to start: {}",
                    line.trim()
                )))
            }
            Err(_) => {
                let _ = child.kill();
                Err(VoiceError::Unavailable(
                    "speech engine start-up timed out".into(),
                ))
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub(crate) fn call(&mut self, payload: &[u8]) -> Result<Vec<u8>, VoiceError> {
        let io = |e: std::io::Error| VoiceError::Engine(e.to_string());
        writeln!(self.stdin, "{}", B64.encode(payload)).map_err(io)?;
        self.stdin.flush().map_err(io)?;
        let mut line = String::new();
        if self.stdout.read_line(&mut line).map_err(io)? == 0 {
            return Err(VoiceError::Engine("speech engine exited".into()));
        }
        let (tag, body) = line
            .trim_end()
            .split_once(' ')
            .unwrap_or((line.trim_end(), ""));
        let bytes = B64
            .decode(body)
            .map_err(|e| VoiceError::Engine(e.to_string()))?;
        match tag {
            "OK" => Ok(bytes),
            _ => Err(VoiceError::Engine(
                String::from_utf8_lossy(&bytes).into_owned(),
            )),
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// Offline dictation with the Windows speech recognizer.
pub struct SapiStt(Bridge);

impl SapiStt {
    /// `culture` like "en-US" or "en-GB" (must be an installed recognizer).
    pub fn new(culture: &str) -> Result<Self, VoiceError> {
        Bridge::spawn(&[("NEO_SAPI_MODE", "stt"), ("NEO_SAPI_CULTURE", culture)]).map(Self)
    }
}

impl Stt for SapiStt {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<String, VoiceError> {
        let bytes: Vec<u8> = pcm
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        let text = self.0.call(&bytes)?;
        Ok(String::from_utf8_lossy(&text).trim().to_string())
    }
    fn name(&self) -> &str {
        "windows-sapi"
    }
}

/// Offline speech with a Windows desktop voice (David, Zira, Hazel...).
pub struct SapiTts(Bridge);

impl SapiTts {
    /// `voice` = an installed voice name, or `None` for the system default.
    pub fn new(voice: Option<&str>) -> Result<Self, VoiceError> {
        let mut env = vec![("NEO_SAPI_MODE", "tts")];
        if let Some(v) = voice {
            env.push(("NEO_SAPI_VOICE", v));
        }
        Bridge::spawn(&env).map(Self)
    }
}

impl Tts for SapiTts {
    fn synthesize(&mut self, text: &str) -> Result<(Vec<f32>, u32), VoiceError> {
        let bytes = self.0.call(text.as_bytes())?;
        let pcm = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
            .collect();
        Ok((pcm, RATE))
    }
    fn name(&self) -> &str {
        "windows-sapi"
    }
}

/// A Windows 10/11 voice (George, Susan, Mark, Ravi, Heera, Hazel, Zira, David).
pub struct OneCoreTts {
    bridge: Bridge,
    name: String,
}

impl OneCoreTts {
    /// `voice`: part of the voice's name, e.g. "George".
    pub fn new(voice: &str) -> Result<Self, VoiceError> {
        let bridge = Bridge::spawn(&[("NEO_SAPI_MODE", "tts1"), ("NEO_SAPI_VOICE", voice)])?;
        Ok(Self {
            bridge,
            name: format!("windows voice ({voice})"),
        })
    }
}

impl Tts for OneCoreTts {
    fn synthesize(&mut self, text: &str) -> Result<(Vec<f32>, u32), VoiceError> {
        parse_wav(&self.bridge.call(text.as_bytes())?)
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// 16-bit PCM WAV → mono samples and rate (channels are averaged).
pub fn parse_wav(b: &[u8]) -> Result<(Vec<f32>, u32), VoiceError> {
    let bad = |m: &str| VoiceError::Engine(format!("bad WAV from the voice: {m}"));
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err(bad("no RIFF header"));
    }
    let (mut rate, mut channels, mut bits) = (0u32, 0usize, 0u16);
    let mut i = 12;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        let body = &b[i + 8..(i + 8 + len).min(b.len())];
        if id == b"fmt " && body.len() >= 16 {
            channels = u16::from_le_bytes([body[2], body[3]]) as usize;
            rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            bits = u16::from_le_bytes([body[14], body[15]]);
        } else if id == b"data" {
            if bits != 16 || channels == 0 || rate == 0 {
                return Err(bad(&format!("{bits}-bit, {channels} ch, {rate} Hz")));
            }
            let pcm = body
                .as_chunks::<2>()
                .0
                .chunks_exact(channels)
                .map(|f| {
                    f.iter().map(|s| i16::from_le_bytes(*s) as f32).sum::<f32>()
                        / (channels as f32 * 32768.0)
                })
                .collect();
            return Ok((pcm, rate));
        }
        i += 8 + len + (len & 1);
    }
    Err(bad("no data chunk"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(rate: u32, ch: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut v = b"RIFF".to_vec();
        v.extend((36 + data.len() as u32).to_le_bytes());
        v.extend(b"WAVEfmt ");
        v.extend(16u32.to_le_bytes());
        v.extend(1u16.to_le_bytes());
        v.extend(ch.to_le_bytes());
        v.extend(rate.to_le_bytes());
        v.extend((rate * 2 * ch as u32).to_le_bytes());
        v.extend((2 * ch).to_le_bytes());
        v.extend(16u16.to_le_bytes());
        v.extend(b"data");
        v.extend((data.len() as u32).to_le_bytes());
        v.extend(data);
        v
    }

    #[test]
    fn parses_mono_and_downmixes_stereo() {
        let (pcm, rate) = parse_wav(&wav(16_000, 1, &[0, 16384, -32768])).unwrap();
        assert_eq!((rate, pcm), (16_000, vec![0.0, 0.5, -1.0]));
        let (pcm, rate) = parse_wav(&wav(22_050, 2, &[16384, 0, -16384, -16384])).unwrap();
        assert_eq!((rate, pcm), (22_050, vec![0.25, -0.5]));
        assert!(parse_wav(b"nope").is_err());
    }

    #[test]
    #[ignore] // speaks through Windows; run with --ignored
    fn onecore_george_speaks() {
        let mut tts = OneCoreTts::new("George").expect("George voice");
        let t = std::time::Instant::now();
        let (pcm, rate) = tts
            .synthesize("Good evening. Neo is ready.")
            .expect("speak");
        eprintln!(
            "{} samples at {rate} Hz in {} ms",
            pcm.len(),
            t.elapsed().as_millis()
        );
        assert!(pcm.len() as f32 / rate as f32 > 1.0);
        assert!(pcm.iter().any(|s| s.abs() > 0.05));
    }

    /// Round trip through the real engines: speak a phrase, then recognize it.
    /// Ignored by default (needs Windows speech components, takes a few seconds).
    #[test]
    #[ignore]
    fn tts_then_stt_round_trip() {
        let mut tts = SapiTts::new(None).expect("tts");
        let (pcm, rate) = tts.synthesize("what time is it").expect("speak");
        assert_eq!(rate, RATE);
        assert!(pcm.len() > RATE as usize / 2, "too short: {}", pcm.len());
        let mut stt = SapiStt::new("en-US").expect("stt");
        let text = stt.transcribe(&pcm).expect("hear").to_lowercase();
        assert!(text.contains("time"), "heard {text:?}");
    }
}
