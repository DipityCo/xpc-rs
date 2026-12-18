//! Checks launch events against launchd. The test bootstraps a launch agent that runs this binary
//! as its job, posts the notifications its plist lists, and reads what the job's handler saw.
//!
//! It loads a job into the user's launchd domain, so `cargo test` skips this target unless it's
//! named, as `cargo test -p xpc --test launch_events` does.

use std::{
    env,
    ffi::CStr,
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::{self, Command},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use xpc::event_stream::{self, NAME_KEY};

const STREAM: &CStr = c"com.apple.notifyd.matching";
const TIMEOUT: Duration = Duration::from_secs(30);
const LABEL_PREFIX: &str = "com.github.dipityco.xpc-rs.launch-events.";
/// The file that ends the handler's call for `second`, next to the job's log
const RELEASE: &str = "release";
/// How long the test watches for `third` while the call for `second` is blocked
const HOLD: Duration = Duration::from_millis(1500);

fn main() {
    let args: Vec<String> = env::args().collect();
    if let [_, flag, out] = args.as_slice()
        && flag == "--job"
    {
        job(Path::new(out));
    }
    launchd_delivers_queued_events_one_at_a_time();
}

/// The launchd job. It waits before setting its handler, so the event that launched it is queued,
/// then records each event and whether two calls overlapped. The call for `second` blocks until
/// the test creates the release file, so the test can check that `third` waits for it.
#[expect(unsafe_code, reason = "sets the job's event stream handler")]
fn job(out: &Path) -> ! {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static LOG: OnceLock<Mutex<File>> = OnceLock::new();
    let record = |line: &str| {
        let mut log = LOG.get().unwrap().lock().unwrap();
        writeln!(log, "{line}").unwrap();
    };
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .unwrap();
    LOG.set(Mutex::new(file)).unwrap();
    let release = out.with_file_name(RELEASE);

    thread::sleep(Duration::from_secs(1));
    // SAFETY: The job is this binary's own process, and only this function sets a handler in it
    unsafe {
        event_stream::set_handler(STREAM, move |event| {
            if RUNNING.swap(true, Ordering::SeqCst) {
                record("overlap");
            }
            let name = event.get_as::<&CStr>(NAME_KEY).unwrap().to_str().unwrap();
            record(&format!("event {name}"));
            if name == "second" {
                let start = Instant::now();
                while !release.exists() {
                    if start.elapsed() > TIMEOUT {
                        record("release timed out");
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
            RUNNING.store(false, Ordering::SeqCst);
            record(&format!("done {name}"));
        });
    }

    thread::sleep(TIMEOUT);
    process::exit(0)
}

fn launchd_delivers_queued_events_one_at_a_time() {
    let job = Job::bootstrap();

    // The first notification launches the job, and its event waits for the handler. launchd may
    // subscribe to the job's notifications after bootstrap returns, so it's reposted until the job
    // logs it.
    job.post_until("first", "event first");

    // The call for `second` blocks until the release file exists, so `third` must wait for it
    job.post("second");
    job.wait_for("event second");
    job.post("third");
    // A call that starts while another runs logs `overlap`, or trips the library's own guard, which
    // panics and aborts the job
    let start = Instant::now();
    while start.elapsed() < HOLD {
        let log = job.log();
        assert!(
            !log.lines().any(|l| l == "event third" || l == "overlap") && !job.panicked(),
            "the handler ran for third while its call for second was still running:\n{}",
            job.report()
        );
        thread::sleep(Duration::from_millis(50));
    }
    File::create(job.dir.join(RELEASE)).unwrap();
    job.wait_for("event third");
    // Every call logs `done` last, so no call is still running after this
    job.wait_for("done third");

    let log = job.log();
    assert!(
        !log.contains("overlap"),
        "two handler calls overlapped:\n{log}"
    );
    // A repost of the first notification may be delivered too
    let rest = log
        .lines()
        .filter(|l| l.starts_with("event ") && *l != "event first")
        .count();
    assert_eq!(rest, 2, "{log}");
}

/// A launch agent for this binary, booted out on drop.
struct Job {
    label: String,
    domain: String,
    dir: PathBuf,
    out: PathBuf,
}

impl Job {
    fn bootstrap() -> Self {
        let uid = Command::new("id").arg("-u").output().unwrap();
        assert!(uid.status.success(), "{uid:?}");
        let domain = format!("gui/{}", String::from_utf8(uid.stdout).unwrap().trim());
        Self::boot_out_leftovers(&domain);

        let label = format!("{LABEL_PREFIX}{}", process::id());
        let dir = env::temp_dir().join(&label);
        // A run with the same PID may have left this directory behind, and its log would already
        // pass, so each run starts from an empty one
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let out = dir.join("events.log");
        let plist = dir.join("job.plist");
        fs::write(&plist, Self::plist(&label, &out)).unwrap();

        let job = Self {
            label,
            domain,
            dir,
            out,
        };
        let status = Command::new("launchctl")
            .args(["bootstrap", &job.domain])
            .arg(&plist)
            .status()
            .unwrap();
        assert!(status.success(), "launchctl bootstrap failed: {status}");
        job
    }

    /// Boots out jobs that an interrupted run left loaded, since `Drop` doesn't run on a signal. A
    /// job whose run is still alive belongs to a concurrent run, so it's left alone.
    fn boot_out_leftovers(domain: &str) {
        let list = Command::new("launchctl").arg("list").output().unwrap();
        assert!(list.status.success(), "{list:?}");
        for label in String::from_utf8(list.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.split('\t').nth(2))
            .filter(|label| {
                label
                    .strip_prefix(LABEL_PREFIX)
                    .is_some_and(|pid| !Self::another_run_is_alive(pid))
            })
        {
            let status = Command::new("launchctl")
                .args(["bootout", &format!("{domain}/{label}")])
                .status();
            // A job that's still loaded may still write to its directory, so the directory stays
            if status.is_ok_and(|s| s.success()) {
                let _ = fs::remove_dir_all(env::temp_dir().join(label));
            }
        }
    }

    /// Whether `pid`, from a job's label, is another test run that's still running. A process with
    /// that PID counts only if it runs this test target, since the system reuses PIDs.
    fn another_run_is_alive(pid: &str) -> bool {
        if pid == process::id().to_string() {
            return false;
        }
        let Ok(ps) = Command::new("ps").args(["-o", "comm=", "-p", pid]).output() else {
            return false;
        };
        // Cargo names the binary `launch_events-<hash>`, and the hash differs between builds, such
        // as with other features or another profile
        let target = |path: &Path| {
            let name = path.file_name()?.to_str()?;
            Some(
                name.rsplit_once('-')
                    .map_or(name, |(target, _)| target)
                    .to_owned(),
            )
        };
        let exe = env::current_exe().unwrap();
        let comm = String::from_utf8_lossy(&ps.stdout);
        ps.status.success() && target(Path::new(comm.trim())) == target(&exe)
    }

    fn plist(label: &str, out: &Path) -> String {
        // Paths go into XML, so `&` and `<` in them must be escaped
        let escape = |path: &Path| {
            path.display()
                .to_string()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
        };
        let exe = env::current_exe().unwrap();
        let mut events = String::new();
        for name in ["first", "second", "third"] {
            write!(
                events,
                "<key>{name}</key><dict><key>Notification</key>\
                 <string>{label}.{name}</string></dict>"
            )
            .unwrap();
        }
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array>
<string>{}</string><string>--job</string><string>{}</string>
</array>
<key>LaunchEvents</key><dict><key>{}</key><dict>{events}</dict></dict>
<key>StandardErrorPath</key><string>{}</string>
</dict></plist>
"#,
            escape(&exe),
            escape(out),
            STREAM.to_str().unwrap(),
            escape(&out.with_file_name("stderr.log")),
        )
    }

    fn post(&self, name: &str) {
        let status = Command::new("notifyutil")
            .arg("-p")
            .arg(format!("{}.{name}", self.label))
            .status()
            .unwrap();
        assert!(status.success(), "notifyutil failed: {status}");
    }

    /// Posts `name` every few seconds until the job logs `line`.
    fn post_until(&self, name: &str, line: &str) {
        let start = Instant::now();
        loop {
            self.post(name);
            let posted = Instant::now();
            while posted.elapsed() < Duration::from_secs(5) {
                if self.log().lines().any(|l| l == line) {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "the job never logged {line:?}:\n{}",
                self.report()
            );
        }
    }

    /// The job's log and standard error, for a failure message
    fn report(&self) -> String {
        format!("{}\nstderr:\n{}", self.log(), self.stderr())
    }

    fn stderr(&self) -> String {
        fs::read_to_string(self.out.with_file_name("stderr.log")).unwrap_or_default()
    }

    /// Whether the job panicked, which aborts it
    fn panicked(&self) -> bool {
        self.stderr().contains("panicked")
    }

    fn log(&self) -> String {
        match fs::read_to_string(&self.out) {
            Ok(log) => log,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => panic!("{error}"),
        }
    }

    fn wait_for(&self, line: &str) {
        let start = Instant::now();
        while !self.log().lines().any(|l| l == line) {
            assert!(
                start.elapsed() < TIMEOUT && !self.panicked(),
                "the job never logged {line:?}:\n{}",
                self.report()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let target = format!("{}/{}", self.domain, self.label);
        let status = Command::new("launchctl")
            .args(["bootout", &target])
            .status();
        let booted_out = matches!(&status, Ok(s) if s.success());
        // A job left loaded is booted out by the next run's sweep, which finds it by its label. Its
        // directory stays until then, so its log and standard error can show what went wrong.
        if booted_out {
            let _ = fs::remove_dir_all(&self.dir);
        }
        assert!(
            thread::panicking() || booted_out,
            "launchctl bootout {target} failed with {status:?}, and the job's files are kept in {}",
            self.dir.display()
        );
    }
}
