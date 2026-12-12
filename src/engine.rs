use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::thread;
use std::time::{Duration, Instant};

pub struct Process(Child);

impl Process {
    pub fn start(command: &mut Command, binary: &str) -> io::Result<Self> {
        command.process_group(0).spawn().map(Self).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    error.kind(),
                    format!("Install {binary} and restart Shelter"),
                )
            } else {
                error
            }
        })
    }

    pub fn stdout(&mut self) -> Option<ChildStdout> {
        self.0.stdout.take()
    }

    pub fn stderr(&mut self) -> Option<ChildStderr> {
        self.0.stderr.take()
    }

    pub fn stdin(&mut self) -> Option<ChildStdin> {
        self.0.stdin.take()
    }

    pub fn status(&mut self) -> io::Result<Option<ExitStatus>> {
        self.0.try_wait()
    }

    fn signal_group(&self, signal: libc::c_int) {
        // Each engine has its own process group, including any FFmpeg subprocess.
        unsafe { libc::kill(-(self.0.id() as libc::pid_t), signal) };
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.status(), Ok(Some(_))) {
            self.signal_group(libc::SIGTERM);
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if matches!(self.status(), Ok(Some(_))) {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            self.signal_group(libc::SIGKILL);
            let _ = self.0.wait();
        }
    }
}
