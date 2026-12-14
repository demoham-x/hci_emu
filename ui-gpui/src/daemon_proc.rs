//! Auto-spawns and manages the Python HCIEMU WebSocket daemon as a background
//! child process if one is not already listening on `127.0.0.1:<port>`, while
//! reporting live startup progress & stderr diagnostics into `SharedState`.

use crate::rpc::SharedState;
use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct ManagedDaemon {
    child: Mutex<Option<Child>>,
}

impl ManagedDaemon {
    pub fn ensure_running(port: u16, shared: Arc<Mutex<SharedState>>) -> Self {
        let daemon = Self {
            child: Mutex::new(None),
        };
        daemon.start_if_needed(port, shared);
        daemon
    }

    pub fn start_if_needed(&self, port: u16, shared: Arc<Mutex<SharedState>>) {
        let push = |msg: String| {
            let mut st = shared.lock().unwrap();
            st.push_daemon_step(msg);
        };

        let addr = format!("127.0.0.1:{port}");
        push(format!("Checking if daemon is already listening on {addr}..."));
        if TcpStream::connect_timeout(&addr.parse().unwrap(), Duration::from_millis(120)).is_ok() {
            push(format!("Found running daemon on {addr}, connecting WebSocket..."));
            return;
        }

        let Some((python_exe, script_path)) = Self::locate_daemon() else {
            push("ERROR: Could not locate src/hciemu/daemon/server.py".into());
            return;
        };

        push(format!(
            "Spawning Python daemon: {} {}",
            python_exe.display(),
            script_path.display()
        ));

        let mut cmd = Command::new(&python_exe);
        cmd.arg(&script_path)
            .arg("--port")
            .arg(port.to_string())
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        match cmd.spawn() {
            Ok(mut child) => {
                let pid = child.id();
                push(format!(
                    "Python daemon started (PID {pid}). Loading Bumble stack (~5-20s on first start)..."
                ));
                if let Some(stderr) = child.stderr.take() {
                    let shared_err = Arc::clone(&shared);
                    thread::spawn(move || {
                        let reader = BufReader::new(stderr);
                        for line in reader.lines().map_while(Result::ok) {
                            let trimmed = line.trim();
                            if !trimmed.is_empty() {
                                let mut st = shared_err.lock().unwrap();
                                st.push_daemon_step(format!("[daemon] {trimmed}"));
                            }
                        }
                    });
                }
                let mut guard = self.child.lock().unwrap();
                *guard = Some(child);
            }
            Err(err) => {
                push(format!("ERROR: Failed to spawn Python daemon: {err}"));
            }
        }
    }

    fn locate_daemon() -> Option<(PathBuf, PathBuf)> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.clone());
            if let Some(parent) = cwd.parent() {
                candidates.push(parent.to_path_buf());
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            let mut cur = exe.parent();
            for _ in 0..5 {
                if let Some(dir) = cur {
                    candidates.push(dir.to_path_buf());
                    cur = dir.parent();
                }
            }
        }

        for root in candidates {
            let script = root.join("src").join("hciemu").join("daemon").join("server.py");
            if script.is_file() {
                let venv_py = root.join("venv").join("Scripts").join("python.exe");
                if venv_py.is_file() {
                    return Some((venv_py, script));
                }
                return Some((PathBuf::from("python"), script));
            }
        }
        None
    }
    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                let pid = child.id();
                #[cfg(windows)]
                {
                    let mut tk = Command::new("taskkill");
                    tk.args(["/F", "/T", "/PID", &pid.to_string()])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .creation_flags(CREATE_NO_WINDOW);
                    let _ = tk.status();
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

impl Drop for ManagedDaemon {
    fn drop(&mut self) {
        self.shutdown();
    }
}
