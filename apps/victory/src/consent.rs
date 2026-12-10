//! Startup consent for an owned launcher child, with the standalone console as
//! the default. The launcher owns the dialog and the child owns the download.

use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const MODE_ENV: &str = "VICTORY_LAUNCHER_PROMPTS";
const PREFIX: &[u8] = b"VICTORY-LAUNCHER-PROMPT ";
const MAX_REPLY_BYTES: usize = 4096;
static SEQUENCE: AtomicU32 = AtomicU32::new(1);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Prompt<'a> {
    pub(crate) kind: &'a str,
    pub(crate) title: &'a str,
    pub(crate) message: &'a str,
    pub(crate) source: &'a str,
    pub(crate) bytes: u64,
    pub(crate) required: bool,
    pub(crate) default_accept: bool,
}

#[derive(Serialize)]
struct Request<'a> {
    schema: u8,
    id: &'a str,
    pid: u32,
    #[serde(flatten)]
    prompt: &'a Prompt<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Decision {
    Accept,
    Decline,
    Cancel,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    schema: u8,
    id: String,
    pid: u32,
    decision: Decision,
    remember: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Accept,
    Decline { remember: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Console,
    Launcher,
}

impl Mode {
    pub(crate) fn for_play(launcher: bool) -> Result<Self> {
        let transport = std::env::var_os(MODE_ENV);
        Self::for_transport(launcher, transport.as_deref().and_then(std::ffi::OsStr::to_str))
    }

    fn for_transport(launcher: bool, transport: Option<&str>) -> Result<Self> {
        if !launcher {
            return Ok(Self::Console);
        }
        anyhow::ensure!(
            transport == Some("stdio"),
            "Launcher startup consent requires {MODE_ENV}=stdio. Open Vicio and start again."
        );
        Ok(Self::Launcher)
    }

    pub(crate) fn can_prompt(self) -> bool {
        self == Self::Launcher || io::stdin().is_terminal()
    }

    pub(crate) fn ask(self, prompt: Prompt<'_>, console: impl FnOnce() -> Answer) -> Result<Answer> {
        if self == Self::Console {
            return Ok(console());
        }
        let pid = std::process::id();
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let id = format!("{pid}-{sequence}");
        let request = Request { schema: 1, id: &id, pid, prompt: &prompt };
        exchange(&request, &mut io::stdin().lock(), &mut io::stdout().lock())
    }
}

pub(crate) fn console_answer(question: &str, default_accept: bool) -> Answer {
    print!("{question}");
    let _ = io::stdout().flush();
    let mut reply = String::new();
    let _ = io::stdin().read_line(&mut reply);
    let reply = reply.trim().to_ascii_lowercase();
    let accept = if default_accept { !reply.starts_with('n') } else { reply.starts_with('y') };
    if accept { Answer::Accept } else { Answer::Decline { remember: true } }
}

fn exchange(request: &Request<'_>, input: &mut impl BufRead, output: &mut impl Write) -> Result<Answer> {
    output.write_all(PREFIX).context("sending startup consent prompt to Vicio")?;
    serde_json::to_writer(&mut *output, request).context("encoding startup consent prompt")?;
    output.write_all(b"\n").context("sending startup consent prompt to Vicio")?;
    output.flush().context("flushing startup consent prompt to Vicio")?;

    let mut line = Vec::new();
    input.take((MAX_REPLY_BYTES + 1) as u64).read_until(b'\n', &mut line)
        .context("reading startup consent from Vicio")?;
    anyhow::ensure!(line.len() <= MAX_REPLY_BYTES, "Startup consent reply from Vicio exceeds 4 KiB.");
    anyhow::ensure!(line.ends_with(b"\n"), "Vicio closed startup consent before replying. Open the launcher and start again.");
    let reply: Reply = serde_json::from_slice(&line)
        .context("Invalid startup consent reply from Vicio. Open the launcher and start again.")?;
    anyhow::ensure!(
        reply.schema == request.schema && reply.id == request.id && reply.pid == request.pid,
        "Startup consent did not match this Vicio launch. Open the launcher and start again."
    );
    match reply.decision {
        Decision::Accept => Ok(Answer::Accept),
        Decision::Decline if request.prompt.required => {
            anyhow::bail!("{} is required to start this title; the download was declined.", request.prompt.title)
        }
        Decision::Decline => Ok(Answer::Decline { remember: reply.remember }),
        Decision::Cancel => anyhow::bail!("Startup cancelled while waiting for consent for {}.", request.prompt.title),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(required: bool) -> Prompt<'static> {
        Prompt {
            kind: "d3d12-runtime", title: "Direct3D 12 runtime",
            message: "Download a runtime for this title?\nReview its licence.",
            source: "https://api.nuget.org", bytes: 22_000_000, required, default_accept: true,
        }
    }

    fn request<'a>(prompt: &'a Prompt<'a>) -> Request<'a> {
        Request { schema: 1, id: "42-7", pid: 42, prompt }
    }

    fn response(decision: &str, remember: bool) -> String {
        format!("{{\"schema\":1,\"id\":\"42-7\",\"pid\":42,\"decision\":\"{decision}\",\"remember\":{remember}}}\r\n")
    }

    #[test]
    fn consent_mode_requires_explicit_play_flag_and_exact_transport() {
        assert_eq!(Mode::for_transport(false, None).unwrap(), Mode::Console);
        assert_eq!(Mode::for_transport(false, Some("stdio")).unwrap(), Mode::Console);
        assert_eq!(Mode::for_transport(true, Some("stdio")).unwrap(), Mode::Launcher);
        assert!(Mode::for_transport(true, Some("STDIO")).is_err());
        assert!(Mode::for_transport(true, None).is_err());
    }

    #[test]
    fn consent_emits_one_framed_prompt_and_reads_only_one_reply() {
        let reply = response("accept", false) + "unused next line\n";
        let mut input = reply.as_bytes();
        let mut output = Vec::new();
        let prompt = prompt(true);
        assert_eq!(exchange(&request(&prompt), &mut input, &mut output).unwrap(), Answer::Accept);
        assert_eq!(input, b"unused next line\n");
        assert!(output.ends_with(b"\n"));
        assert_eq!(output.iter().filter(|&&byte| byte == b'\n').count(), 1);
        let value: serde_json::Value = serde_json::from_slice(output.strip_prefix(PREFIX).unwrap()).unwrap();
        assert_eq!((value["schema"].as_u64(), value["id"].as_str(), value["pid"].as_u64()), (Some(1), Some("42-7"), Some(42)));
        assert_eq!((value["kind"].as_str(), value["title"].as_str(), value["required"].as_bool()), (Some(prompt.kind), Some(prompt.title), Some(true)));
        assert_eq!((value["message"].as_str(), value["source"].as_str(), value["bytes"].as_u64(), value["defaultAccept"].as_bool()),
            (Some(prompt.message), Some(prompt.source), Some(prompt.bytes), Some(prompt.default_accept)));
    }

    #[test]
    fn consent_distinguishes_optional_decline_required_decline_and_cancel() {
        for remember in [false, true] {
            let reply = response("decline", remember);
            assert_eq!(
                exchange(&request(&prompt(false)), &mut reply.as_bytes(), &mut Vec::new()).unwrap(),
                Answer::Decline { remember }
            );
            let error = exchange(&request(&prompt(true)), &mut reply.as_bytes(), &mut Vec::new()).unwrap_err();
            assert!(error.to_string().contains("required"));
        }
        let error = exchange(&request(&prompt(false)), &mut response("cancel", false).as_bytes(), &mut Vec::new()).unwrap_err();
        assert!(error.to_string().contains("cancelled"));
    }

    #[test]
    fn consent_fails_closed_on_eof_overlength_and_invalid_reply() {
        let valid = response("accept", false);
        let oversized = " ".repeat(MAX_REPLY_BYTES) + &valid;
        for reply in [
            String::new(),
            valid.trim_end().to_owned(),
            valid.replace("42-7", "42-8"),
            valid.replace("\"pid\":42", "\"pid\":17"),
            valid.replace("\"schema\":1", "\"schema\":2"),
            valid.replace("\"remember\":false", "\"remember\":0"),
            valid.replace(",\"remember\":false", ""),
            valid.replace("\"remember\":false", "\"remember\":false,\"more\":true"),
            valid.replace("\"remember\":false", "\"remember\":false,\"remember\":false"),
            valid.replace("accept", "yes"),
            oversized,
            "not JSON\n".to_owned(),
        ] {
            assert!(exchange(&request(&prompt(false)), &mut reply.as_bytes(), &mut Vec::new()).is_err(), "{reply:?}");
        }
    }
}
