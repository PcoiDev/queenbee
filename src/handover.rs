//! handover.rs lets a running agent give its session to a newer one without
//! closing the macro, so updating Queenbee never needs the sessions to be
//! restarted. `agent.rs` notices that `bin\queenbee.exe` changed and uses
//! this file to start it; the macro and Roblox don't see anything.
//!
//! What must survive is the agent's hold on its programs: the job objects of
//! `jobs.rs`, which carry the memory limit and are the only way to tell the
//! macro runs and to stop it. A job can't be found again once its last
//! handle is closed, so the old agent starts the new one while it still runs
//! and lets it inherit the handles, whose numbers go on the command line.
//!
//! ```text
//! old agent                              new agent
//! starts it, waits  ─── --take-over ──▶  reads the handles, checks them
//!                   ◀────── event ─────  says it is ready
//! exits                                  waits for the single-agent mutex,
//!                                        then goes on with the same macro
//! ```
//!
//! If the new agent doesn't say it is ready (it crashed, or is too old to
//! know `--take-over`), the old one stops it and stays: a session never ends
//! up without an agent because of an update.

use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, OpenEventW, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows::core::HSTRING;

/// Follows `--agent` on the command line of an agent that takes over.
const TAKE_OVER: &str = "--take-over";
/// How long the old agent waits for the new one. Less than the 10 seconds
/// after which Queenbee takes a silent agent for a dead one.
const READY_WAIT: Duration = Duration::from_secs(8);

/// Handover is what an agent leaves to the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handover {
    pub from: u32,                // process id of the old agent
    pub bee_job: usize,           // handle of its `BeeJob`
    pub macro_job: Option<usize>, // handle of its `MacroJob`, if a macro was started
    pub wanted: bool,             // the macro should be running
    pub restarts: u32,            // crashed macros restarted so far
}

impl Handover {
    /// args writes the new agent's command line, read back by `parse`.
    pub fn args(&self) -> Vec<String> {
        vec![
            "--agent".to_owned(),
            TAKE_OVER.to_owned(),
            self.from.to_string(),
            self.bee_job.to_string(),
            self.macro_job.unwrap_or(0).to_string(),
            u8::from(self.wanted).to_string(),
            self.restarts.to_string(),
        ]
    }

    /// parse reads what follows `--agent`. `Ok(None)` means an ordinary
    /// start; an incomplete or unreadable handover is an error.
    pub fn parse(args: &[String]) -> anyhow::Result<Option<Self>> {
        if args.first().map(String::as_str) != Some(TAKE_OVER) {
            return Ok(None);
        }
        let [_, from, bee_job, macro_job, wanted, restarts] = args else {
            bail!("incomplete handover");
        };
        Ok(Some(Self {
            from: from.parse()?,
            bee_job: bee_job.parse()?,
            macro_job: Some(macro_job.parse()?).filter(|&handle| handle != 0),
            wanted: wanted == "1",
            restarts: restarts.parse()?,
        }))
    }
}

/// event_name names the event the new agent sets once it is ready, in this
/// session only.
fn event_name(from: u32) -> HSTRING {
    HSTRING::from(format!("Local\\QueenbeeAgentReady-{from}"))
}

/// start runs `command`, the new agent, and waits until it says it is ready.
/// On success the caller must exit: the new agent waits for that. On error
/// the new agent is stopped and the caller goes on as before.
///
/// The job handles must be inheritable when it is called; `Command` lets its
/// child inherit them.
pub fn start(command: &mut Command) -> anyhow::Result<()> {
    // The event is named after this process: two handovers at once would hear
    // each other's answer (the tests run several in one process).
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: plain call; the handle is closed below.
    let event = unsafe { CreateEventW(None, true, false, &event_name(std::process::id()))? };
    // An agent started earlier may still hold the event it has just set.
    // SAFETY: valid event handle.
    unsafe { ResetEvent(event)? };
    let result = command
        .spawn()
        .context("cannot start the new agent")
        .and_then(|mut child| {
            let end = Instant::now() + READY_WAIT;
            loop {
                // SAFETY: valid event handle.
                if unsafe { WaitForSingleObject(event, 50) } == WAIT_OBJECT_0 {
                    return Ok(());
                }
                if let Ok(Some(status)) = child.try_wait() {
                    bail!("the new agent ended at once ({status})");
                }
                if Instant::now() >= end {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("the new agent did not answer");
                }
            }
        });
    // SAFETY: created above, closed once.
    let _ = unsafe { CloseHandle(event) };
    result
}

/// ready tells the old agent `from` that this one can take over.
pub fn ready(from: u32) -> anyhow::Result<()> {
    // SAFETY: plain calls; the handle is closed right after use.
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, false, &event_name(from))
            .context("the old agent is gone")?;
        let set = SetEvent(event);
        let _ = CloseHandle(event);
        set.context("cannot answer the old agent")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a_handover_survives_the_command_line writes a handover as arguments
    /// and reads it back, with and without a macro. An ordinary start is not
    /// one, and a cut one is refused rather than half read.
    #[test]
    fn a_handover_survives_the_command_line() {
        for macro_job in [Some(520), None] {
            let handover = Handover {
                from: 4321,
                bee_job: 512,
                macro_job,
                wanted: true,
                restarts: 3,
            };
            let args = handover.args();
            assert_eq!(args[0], "--agent");
            assert_eq!(Handover::parse(&args[1..]).unwrap(), Some(handover));
            assert!(Handover::parse(&args[1..4]).is_err());
        }
        assert_eq!(Handover::parse(&[]).unwrap(), None);
    }

    /// an_agent_that_ends_at_once_is_refused starts a program that knows
    /// nothing of handovers: the old agent must hear it failed, and quickly.
    #[test]
    fn an_agent_that_ends_at_once_is_refused() {
        let mut command = Command::new("cmd.exe");
        command.args(["/c", "exit"]);
        assert!(start(&mut command).is_err());
    }
}
