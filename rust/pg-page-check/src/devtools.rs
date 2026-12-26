//! Drive Chromium through its inherited DevTools pipe.

use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Write},
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Child, Command},
    time::{Duration, Instant},
};

pub(super) struct Browser {
    pub(super) child: Child,
    pub(super) devtools: DevTools,
}

impl Browser {
    /// Keep the private navigation URL off the argument list and own the browser process group.
    pub(super) fn launch(command: &mut Command) -> io::Result<Self> {
        let (parent, target) = UnixStream::pair()?;
        let fd = target.as_raw_fd();
        command
            .process_group(0)
            .arg("--remote-debugging-pipe")
            .arg("about:blank");
        // Chromium reads fd 3 and writes fd 4. Duplicate above both before replacing either.
        unsafe {
            command.pre_exec(move || {
                let source = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 5);
                if source < 0 {
                    return Err(io::Error::last_os_error());
                }
                let mapped = libc::dup2(source, 3) >= 0 && libc::dup2(source, 4) >= 0;
                let error = (!mapped).then(io::Error::last_os_error);
                libc::close(source);
                error.map_or(Ok(()), Err)
            });
        }
        let child = command.spawn()?;
        Ok(Self {
            child,
            devtools: DevTools {
                wire: BufReader::new(parent),
                id: 0,
                session: None,
            },
        })
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // A wrapper can have a Chromium child even after the wrapper has exited.
        unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

pub(super) struct DevTools {
    wire: BufReader<UnixStream>,
    id: u64,
    session: Option<Value>,
}

impl DevTools {
    /// Open the page with an exact CSS viewport on both desktop and phone.
    pub(super) fn navigate(
        &mut self,
        url: &str,
        width: u32,
        height: u32,
        end: Instant,
    ) -> io::Result<()> {
        let target = self.call("Target.createTarget", json!({"url": "about:blank"}), end)?;
        let attached = self.call(
            "Target.attachToTarget",
            json!({"targetId": target["targetId"], "flatten": true}),
            end,
        )?;
        self.session = Some(attached["sessionId"].clone());
        self.resize(width, height, end)?;
        self.call(
            "Emulation.setTimezoneOverride",
            json!({"timezoneId": "America/New_York"}),
            end,
        )?;
        // The server starts responding after this command has been sent.
        self.send("Page.navigate", json!({"url": url}), end)?;
        Ok(())
    }

    /// Run the read-only check once the requested document has loaded.
    pub(super) fn evaluate_when_loaded(
        &mut self,
        url: &url::Url,
        probe: &str,
        end: Instant,
    ) -> io::Result<Vec<String>> {
        let at = serde_json::to_string(url.as_str())?;
        let expression = format!(
            "(location.origin + location.pathname) === {at} && document.readyState !== 'loading'"
        );
        loop {
            let ready = self.call(
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true}),
                end,
            )?;
            if ready["result"]["value"] == true {
                break;
            }
            if Instant::now() >= end {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "deployed /next/ did not load",
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let result = self.call(
            "Runtime.evaluate",
            json!({
                "expression": probe, "returnByValue": true, "awaitPromise": true
            }),
            end,
        )?;
        serde_json::from_value(result["result"]["value"].clone()).map_err(|error| {
            io::Error::other(format!("React probe did not return faults: {error}"))
        })
    }

    /// Send trusted pointer and keyboard input to the page.
    pub(super) fn input(&mut self, action: &Value, end: Instant) -> io::Result<()> {
        match action["kind"].as_str() {
            Some("click") => {
                let coordinate = |name| {
                    action[name]
                        .as_f64()
                        .ok_or_else(|| io::Error::other("invalid browser click coordinate"))
                };
                let (x, y) = (coordinate("x")?, coordinate("y")?);
                for (kind, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
                    self.call("Input.dispatchMouseEvent",
                        json!({"type": kind, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": 1}), end)?;
                }
            }
            Some("key") => {
                let key = action["key"]
                    .as_str()
                    .ok_or_else(|| io::Error::other("missing browser key"))?;
                let (code, native) = match key {
                    "ArrowDown" => ("ArrowDown", 40),
                    "ArrowLeft" => ("ArrowLeft", 37),
                    "ArrowRight" => ("ArrowRight", 39),
                    "Enter" => ("Enter", 13),
                    "Escape" => ("Escape", 27),
                    "Home" => ("Home", 36),
                    "n" => ("KeyN", 78),
                    _ => return Err(io::Error::other("unsupported browser key")),
                };
                for kind in ["rawKeyDown", "keyUp"] {
                    self.call("Input.dispatchKeyEvent",
                        json!({"type": kind, "key": key, "code": code, "windowsVirtualKeyCode": native}), end)?;
                }
            }
            Some("resize") => {
                let dimension = |name: &str| {
                    action[name]
                        .as_u64()
                        .and_then(|value| u32::try_from(value).ok())
                        .filter(|value| (1..=8192).contains(value))
                        .ok_or_else(|| io::Error::other("invalid browser resize dimension"))
                };
                self.resize(dimension("width")?, dimension("height")?, end)?;
            }
            _ => return Err(io::Error::other("unsupported browser input")),
        }
        Ok(())
    }

    /// Set the CSS viewport and let Chromium deliver its resize event.
    fn resize(&mut self, width: u32, height: u32, end: Instant) -> io::Result<()> {
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": width, "height": height, "deviceScaleFactor": 1, "mobile": false}),
            end,
        )?;
        Ok(())
    }

    /// Send a NUL-framed command and read its response while ignoring unsolicited CDP events.
    fn call(&mut self, method: &str, params: Value, end: Instant) -> io::Result<Value> {
        self.send(method, params, end)?;
        let mut reader = DeadlineReader {
            wire: &mut self.wire,
            end,
        };
        loop {
            let mut reply = Vec::new();
            if reader.read_frame(&mut reply)? == 0 || reply.pop() != Some(0) {
                return Err(io::Error::other(format!(
                    "Chromium closed the DevTools pipe during {method}"
                )));
            }
            let value: Value = serde_json::from_slice(&reply)?;
            if value["id"].as_u64() != Some(self.id) {
                continue;
            }
            if value.get("error").is_some() {
                return Err(io::Error::other(format!("Chromium refused {method}")));
            }
            return Ok(value["result"].clone());
        }
    }

    /// Send one command without waiting for the page to respond.
    fn send(&mut self, method: &str, params: Value, end: Instant) -> io::Result<()> {
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.id += 1;
        let mut message = json!({"id": self.id, "method": method, "params": params});
        if let Some(session) = &self.session {
            message["sessionId"] = session.clone();
        }
        let mut frame = serde_json::to_vec(&message)?;
        frame.push(0);
        self.wire.get_mut().set_write_timeout(Some(remaining))?;
        self.wire.get_mut().write_all(&frame)
    }
}

struct DeadlineReader<'a> {
    wire: &'a mut BufReader<UnixStream>,
    end: Instant,
}

impl DeadlineReader<'_> {
    /// Bound the whole frame, including a peer delivering data a fragment at a time.
    fn read_frame(&mut self, reply: &mut Vec<u8>) -> io::Result<usize> {
        loop {
            let remaining = self.end.saturating_duration_since(Instant::now());
            if remaining == Duration::ZERO {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.wire.get_mut().set_read_timeout(Some(remaining))?;
            let bytes = self.wire.fill_buf()?;
            let frame_end = bytes.iter().position(|byte| *byte == 0);
            let count = frame_end.map_or(bytes.len(), |index| index + 1);
            reply.extend_from_slice(&bytes[..count]);
            self.wire.consume(count);
            if count == 0 || frame_end.is_some() {
                return Ok(reply.len());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A browser that never answers is killed and reaped when startup reaches its deadline.
    #[test]
    fn unresponsive_browser_is_reaped() {
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 20"]);
        let mut browser = Browser::launch(&mut command).unwrap();
        let pid = browser.child.id() as libc::pid_t;
        let end = Instant::now() + Duration::from_millis(100);
        let cause = browser
            .devtools
            .call("Target.createTarget", json!({}), end)
            .unwrap_err();
        drop(browser);
        assert!(
            matches!(
                cause.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ),
            "{cause}"
        );
        // waitpid can only return ECHILD after the owned child has been reaped.
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        assert!(Instant::now() < end + Duration::from_secs(5));
    }
}
