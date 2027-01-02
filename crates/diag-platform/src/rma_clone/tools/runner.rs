//! A private kill-on-close job is attached by CreateProcessW itself. No
//! process can run before containment, and no unrelated process is targeted.
use super::{DismLine, check_cancel, parse_dism_progress, read_output, system_dir};
use crossbeam_channel::{RecvTimeoutError, bounded};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_BROKEN_PIPE, ERROR_HANDLE_EOF, ERROR_PIPE_NOT_CONNECTED, HANDLE,
            HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::{
            JobObjects::{
                CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
                QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
            },
            Pipes::{CreatePipe, PeekNamedPipe},
            Threading::{
                CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
                DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
                InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
                PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
                UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    },
    core::{HSTRING, Owned, PCWSTR, PWSTR},
};

const TICK: Duration = Duration::from_millis(50);

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "RMA:InvalidNativeCommand")
}

// Follow Windows argv quoting rules, including embedded quotes and a final
// backslash in a quoted path. No caller input is interpolated into a script.
fn command_line(cmd: &Command) -> io::Result<Vec<u16>> {
    let mut line = Vec::new();
    for arg in std::iter::once(cmd.get_program()).chain(cmd.get_args()) {
        let units: Vec<_> = arg.encode_wide().collect();
        if units.contains(&0) {
            return Err(bad());
        }
        if !line.is_empty() {
            line.push(32)
        }
        if !units.is_empty() && !units.iter().any(|c| matches!(*c, 9 | 10 | 13 | 32 | 34)) {
            line.extend(units);
            continue;
        }
        line.push(34);
        let mut slashes = 0;
        for unit in units {
            if unit == 92 {
                slashes += 1;
                continue;
            }
            let copies = if unit == 34 { slashes * 2 + 1 } else { slashes };
            line.extend(std::iter::repeat_n(92, copies));
            slashes = 0;
            line.push(unit);
        }
        line.extend(std::iter::repeat_n(92, slashes * 2));
        line.push(34);
    }
    line.push(0);
    if line.len() > 32767 {
        return Err(bad());
    }
    Ok(line)
}

// Native launch does not automatically apply Command::env. Pass an ordered,
// double-NUL-terminated UTF-16 block for the embedded storage script.
fn environment(cmd: &Command) -> io::Result<Option<Vec<u16>>> {
    if cmd.get_envs().next().is_none() {
        return Ok(None);
    }
    let key = |name: &OsStr| name.to_string_lossy().to_uppercase();
    let mut map: BTreeMap<_, (OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| !name.as_encoded_bytes().contains(&b'='))
        .map(|(k, v)| (key(&k), (k, v)))
        .collect();
    for (k, value) in cmd.get_envs() {
        if k.is_empty() || k.as_encoded_bytes().contains(&b'=') {
            return Err(bad());
        }
        if let Some(v) = value {
            map.insert(key(k), (k.to_owned(), v.to_owned()));
        } else {
            map.remove(&key(k));
        }
    }
    let mut block = Vec::new();
    for (name, value) in map.into_values() {
        if name.as_encoded_bytes().contains(&0) || value.as_encoded_bytes().contains(&0) {
            return Err(bad());
        }
        block.extend(name.encode_wide());
        block.push(61);
        block.extend(value.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(Some(block))
}

struct Job(Owned<HANDLE>);
impl Job {
    fn new() -> io::Result<Self> {
        // SAFETY: unnamed job with no inherited or shared handle.
        let raw = unsafe { CreateJobObjectW(None, PCWSTR::null()) }?;
        // SAFETY: transfer exactly one successfully created job.
        let job = Self(unsafe { Owned::new(raw) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: exact size and type required by this information class.
        unsafe {
            SetInformationJobObject(
                *job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        }?;
        Ok(job)
    }
    fn empty(&self) -> io::Result<bool> {
        let mut data = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: owned job, writable, aligned, fixed-size SDK structure.
        unsafe {
            QueryInformationJobObject(
                Some(*self.0),
                JobObjectBasicAccountingInformation,
                (&raw mut data).cast(),
                size_of_val(&data) as u32,
                None,
            )
        }?;
        Ok(data.ActiveProcesses == 0)
    }

    fn terminate(&self) -> io::Result<()> {
        // SAFETY: this job contains only this operation's tool and its descendants.
        unsafe { TerminateJobObject(*self.0, 1) }?;
        let now = Instant::now();
        while !self.empty()? {
            if now.elapsed() >= Duration::from_secs(5) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "RMA:NativeCleanupTimeout",
                ));
            }
            thread::sleep(TICK);
        }
        Ok(())
    }
}

struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialized once; storage and attribute values are still live.
        unsafe { DeleteProcThreadAttributeList(self.0) };
    }
}

fn pipe() -> io::Result<(File, File)> {
    let mut read = HANDLE::default();
    let mut write = HANDLE::default();
    // SAFETY: two independent output slots for non-inheritable handles.
    unsafe { CreatePipe(&mut read, &mut write, None, 0) }?;
    // SAFETY: the read end was just created; transfer it exactly once.
    let reader = unsafe { File::from_raw_handle(read.0) };
    // SAFETY: likewise, transfer the distinct write end.
    let writer = unsafe { File::from_raw_handle(write.0) };
    Ok((reader, writer))
}

struct Child {
    job: Job,
    process: Owned<HANDLE>,
}

impl Child {
    fn spawn(cmd: &Command, cancel: &AtomicBool) -> io::Result<(Self, File, File, File)> {
        let sys = system_dir()?;
        let program = cmd.get_program();
        if ![
            "dism.exe",
            "bcdboot.exe",
            r"WindowsPowerShell\v1.0\powershell.exe",
        ]
        .iter()
        .any(|p| sys.join(p).as_os_str().eq_ignore_ascii_case(program))
        {
            return Err(bad());
        }
        let exe = HSTRING::from(program);
        let dir = HSTRING::from(sys.as_os_str());
        let mut line = command_line(cmd)?;
        let env = environment(cmd)?;
        let job = Job::new()?;
        let (input, parent_input) = pipe()?;
        let (stdout, output) = pipe()?;
        let (stderr, errors) = pipe()?;
        let handles = [&input, &output, &errors].map(|h| HANDLE(h.as_raw_handle()));
        let jobs = [*job.0];
        for h in handles {
            // SAFETY: the child-facing ends of our own three pipes only.
            unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }?;
        }
        let mut bytes = 0;
        // SAFETY: size probe; a null list intentionally returns insufficient buffer.
        let _ = unsafe { InitializeProcThreadAttributeList(None, 2, None, &mut bytes) };
        if !(1..=65536).contains(&bytes) {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let pointer = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        // SAFETY: pointer-aligned storage is at least the requested byte size.
        unsafe { InitializeProcThreadAttributeList(Some(pointer), 2, None, &mut bytes) }?;
        let attrs = Attributes(pointer);
        for (kind, list) in [
            (PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs.as_slice()),
            (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles.as_slice()),
        ] {
            // SAFETY: both slices reference arrays declared before the list.
            // They and their handles stay alive until after list destruction.
            unsafe {
                UpdateProcThreadAttribute(
                    attrs.0,
                    0,
                    kind as usize,
                    Some(list.as_ptr().cast()),
                    size_of_val(list),
                    None,
                    None,
                )
            }?;
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: handles[0],
                hStdOutput: handles[1],
                hStdError: handles[2],
                ..Default::default()
            },
            lpAttributeList: attrs.0,
        };
        let mut info = PROCESS_INFORMATION::default();
        check_cancel(cancel)?;
        // SAFETY: absolute System32 executable, mutable NUL-terminated command
        // line, live environment/extended attributes, distinct output struct.
        // HANDLE_LIST restricts inheritance; JOB_LIST attaches before first code.
        unsafe {
            CreateProcessW(
                &exe,
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                true,
                CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                env.as_ref().map(|v| v.as_ptr().cast()),
                &dir,
                (&raw const startup).cast(),
                &mut info,
            )
        }?;
        // SAFETY: successful process creation returns distinct owned handles.
        let process = unsafe { Owned::new(info.hProcess) };
        // SAFETY: there is no further use of the primary thread handle.
        drop(unsafe { Owned::new(info.hThread) });
        Ok((Self { job, process }, stdout, stderr, parent_input))
    }

    fn status(&self) -> io::Result<Option<u32>> {
        // SAFETY: live process handle; nonblocking status check only.
        match unsafe { WaitForSingleObject(*self.process, 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                // SAFETY: process has exited; one writable DWORD.
                unsafe { GetExitCodeProcess(*self.process, &mut code) }?;
                Ok(Some(code))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }
}

// An inherited writer must not hold up cancellation. Peek one private pipe
// from its only reader thread and consume at most the available bytes.
struct Output<'a> {
    file: File,
    done: &'a AtomicBool,
    tail: Option<usize>,
}
impl Read for Output<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.tail == Some(0) {
            return Ok(0);
        }
        loop {
            let done = self.done.load(Ordering::Acquire);
            let mut available = 0;
            // SAFETY: live owned read end, writable count and no data buffers.
            let result = unsafe {
                PeekNamedPipe(
                    HANDLE(self.file.as_raw_handle()),
                    None,
                    0,
                    None,
                    Some(&mut available),
                    None,
                )
            };
            if let Err(e) = result {
                if [
                    ERROR_BROKEN_PIPE,
                    ERROR_PIPE_NOT_CONNECTED,
                    ERROR_HANDLE_EOF,
                ]
                .iter()
                .any(|v| e.code() == v.to_hresult())
                {
                    return Ok(0);
                }
                return Err(e.into());
            }
            if done && self.tail.is_none() {
                self.tail = Some(available as usize)
            }
            let n = buf
                .len()
                .min(available as usize)
                .min(self.tail.unwrap_or(usize::MAX));
            if n > 0 {
                let read = self.file.read(&mut buf[..n])?;
                if let Some(left) = &mut self.tail {
                    *left -= read
                }
                return Ok(read);
            }
            if done {
                return Ok(0);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

struct EndReaders<'a>(&'a AtomicBool);
impl Drop for EndReaders<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn interrupted(cancel: bool, interruptible: bool, elapsed: Duration) -> Option<io::Error> {
    if interruptible && cancel {
        return Some(io::Error::new(io::ErrorKind::Interrupted, "RMA:Cancelled"));
    }
    if elapsed >= Duration::from_secs(if interruptible { 86400 } else { 900 }) {
        return Some(io::Error::new(io::ErrorKind::TimedOut, "RMA:NativeTimeout"));
    }
    None
}

/// The child pauses before its first destructive call. Only a fresh
/// successful revalidation may release it. EOF is always a refusal.
pub(super) enum Mode<'a> {
    Interruptible,
    Atomic,
    Awaiting(&'a mut dyn FnMut() -> io::Result<()>),
}

impl Mode<'_> {
    fn respond(
        &mut self,
        stream_is_stdout: bool,
        text: &str,
        cancel: &AtomicBool,
        input: &mut Option<impl Write>,
    ) -> io::Result<()> {
        let Self::Awaiting(revalidate) = self else {
            return Ok(());
        };
        if !stream_is_stdout || text != "RMA:AwaitingConsent" {
            return Ok(());
        }
        check_cancel(cancel)?;
        revalidate()?;
        check_cancel(cancel)?;
        let mut sender = input.take().ok_or_else(bad)?;
        sender.write_all(b"PROCEED\r\n")?;
        // After authorizing the write, cancellation must wait for a safe
        // boundary. Never terminate a running format to service a click.
        *self = Self::Atomic;
        Ok(())
    }
}

pub(super) fn run(
    command: Command,
    cancel: &AtomicBool,
    mut mode: Mode<'_>,
    mut line: impl FnMut(&str),
) -> io::Result<()> {
    check_cancel(cancel)?;
    let binary = command.get_program().to_string_lossy().into_owned();
    let (child, stdout, stderr, parent_input) = Child::spawn(&command, cancel)?;
    let mut input = matches!(mode, Mode::Awaiting(_)).then_some(parent_input);
    let done = AtomicBool::new(false);
    thread::scope(|scope| -> io::Result<()> {
        // Wake readers before the scope joins them, including a panic in the
        // progress callback. Dropping the job is the final containment guard.
        let _end = EndReaders(&done);
        let (tx, rx) = bounded(64);
        let pipe = |file| Output {
            file,
            done: &done,
            tail: None,
        };
        let stdout = pipe(stdout);
        let stderr = pipe(stderr);
        let other = tx.clone();
        let output = scope.spawn(move || {
            read_output(stdout, |s| {
                let _ = other.send((true, s));
            })
        });
        let errors = scope.spawn(move || {
            read_output(stderr, |s| {
                let _ = tx.send((false, s));
            })
        });
        let start = Instant::now();
        let mut status = None;
        let mut exited = None;
        let mut streams_closed = false;
        let mut last = String::new();
        let mut terminal = None;
        loop {
            if !done.load(Ordering::Acquire) {
                if let Some(reason) = interrupted(
                    cancel.load(Ordering::Acquire),
                    !matches!(mode, Mode::Atomic),
                    start.elapsed(),
                ) {
                    child.job.terminate()?;
                    return Err(reason);
                }
                if status.is_none() {
                    status = child.status()?;
                    if status.is_some() {
                        exited = Some(Instant::now())
                    }
                }
                if let Some(at) = exited {
                    if child.job.empty()? {
                        done.store(true, Ordering::Release);
                    } else if at.elapsed() >= Duration::from_secs(5) {
                        child.job.terminate()?;
                        done.store(true, Ordering::Release);
                    }
                }
            }
            if streams_closed {
                if done.load(Ordering::Acquire) {
                    break;
                }
                // Some tools close both handles before they finish work.
                thread::sleep(TICK);
                continue;
            }
            match rx.recv_timeout(TICK) {
                Ok((stdout, s)) => {
                    mode.respond(stdout, &s, cancel, &mut input)?;
                    if !stdout && s.starts_with("RMA:") {
                        line(&format!("stderr · {s}"));
                        last = s;
                        continue;
                    }
                    if let DismLine::Error(e) = parse_dism_progress(&s) {
                        terminal = Some(e)
                    }
                    line(&s);
                    last = s;
                }
                Err(RecvTimeoutError::Disconnected) => streams_closed = true,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        output
            .join()
            .map_err(|_| io::Error::other("RMA:stdout"))??;
        errors
            .join()
            .map_err(|_| io::Error::other("RMA:stderr"))??;
        let code = status.ok_or_else(|| io::Error::other("RMA:MissingExitStatus"))?;
        if code != 0 {
            return Err(io::Error::other(format!(
                "{binary} · {code} · {}",
                terminal.unwrap_or(last)
            )));
        }
        if matches!(mode, Mode::Awaiting(_)) {
            return Err(io::Error::other("RMA:NoLayoutAuthorization"));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_requires_exact_stdout_marker_and_a_fresh_successful_check() {
        let cancel = AtomicBool::new(false);
        let mut checks = 0;
        let mut check = || {
            checks += 1;
            Ok(())
        };
        let mut gate = Mode::Awaiting(&mut check);
        let mut bytes = Vec::new();
        let mut input = Some(&mut bytes);
        let marker = "RMA:AwaitingConsent";
        gate.respond(false, marker, &cancel, &mut input).unwrap();
        gate.respond(true, "RMA:AwaitingConsent extra", &cancel, &mut input)
            .unwrap();
        assert!(input.as_ref().unwrap().is_empty());
        gate.respond(true, marker, &cancel, &mut input).unwrap();
        gate.respond(true, marker, &cancel, &mut input).unwrap();
        assert!(matches!(gate, Mode::Atomic));
        assert!(input.is_none());
        assert_eq!(checks, 1);
        assert_eq!(bytes, b"PROCEED\r\n");
    }

    #[test]
    fn cancellation_or_changed_media_leaves_the_pipe_empty() {
        for cause in ["before", "during", "changed"] {
            let cancel = AtomicBool::new(cause == "before");
            let mut validate = || {
                assert_ne!(cause, "before");
                if cause == "changed" {
                    return Err(io::Error::other("DriveChanged"));
                }
                cancel.store(true, Ordering::Release);
                Ok(())
            };
            let mut gate = Mode::Awaiting(&mut validate);
            let mut input = Some(Vec::new());
            let failure = gate
                .respond(true, "RMA:AwaitingConsent", &cancel, &mut input)
                .unwrap_err();
            assert_eq!(
                failure.kind(),
                if cause == "changed" {
                    io::ErrorKind::Other
                } else {
                    io::ErrorKind::Interrupted
                }
            );
            assert!(input.unwrap().is_empty());
            assert!(matches!(gate, Mode::Awaiting(_)));
        }
    }

    #[test]
    fn bounded_tail_returns_even_with_a_lingering_writer() {
        let (file, mut write) = pipe().unwrap();
        write.write_all(b"45%\r100%\rDone").unwrap();
        let done = AtomicBool::new(true);
        let input = Output {
            file,
            done: &done,
            tail: None,
        };
        let mut rows = Vec::new();
        read_output(input, |s| rows.push(s)).unwrap();
        assert_eq!(rows, ["45%", "100%", "Done"]);
        drop(write);
    }

    #[test]
    fn child_environment_is_unicode_and_keeps_data_out_of_argv() {
        let mut command = Command::new("tool");
        command.env("RMA_LABEL", "試機 甲").env("RMA_NUMBER", "42");
        let block = environment(&command).unwrap().unwrap();
        assert!(block.ends_with(&[0, 0]));
        for required in ["RMA_LABEL=試機 甲", "RMA_NUMBER=42"] {
            let entry: Vec<_> = required.encode_utf16().collect();
            assert!(block.split(|&c| c == 0).any(|part| part == entry));
        }
        assert!(command.get_args().next().is_none());
    }

    #[test]
    fn command_quoting_round_trips_argv_without_launching_a_process() {
        use windows::Win32::{
            Foundation::{HLOCAL, LocalFree},
            UI::Shell::CommandLineToArgvW,
        };
        let args = [
            r"/ApplyDir:Q:\",
            r"/ImageFile:D:\a & b\file.wim",
            r"/ScratchDir:D:\with spaces\",
            "foo\"bar",
            "",
            "中文",
            "-Command",
            "$x='abc'\n# comment\nWrite-Output $x",
        ];
        let mut cmd = Command::new(r"C:\Windows\System32\dism.exe");
        cmd.args(args);
        let line = command_line(&cmd).unwrap();
        let mut count = 0;
        // SAFETY: parse only, with a terminated command line and writable count.
        let ptr = unsafe { CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut count) };
        assert!(!ptr.is_null());
        // SAFETY: the Windows parser returns count strings in one allocation.
        let parsed = unsafe { std::slice::from_raw_parts(ptr, count as usize) }
            .iter()
            .map(|s| {
                // SAFETY: each parser result remains live until LocalFree below.
                unsafe { s.to_string() }.unwrap()
            })
            .collect::<Vec<_>>();
        // SAFETY: one matching release of the parser's allocation.
        let _ = unsafe { LocalFree(Some(HLOCAL(ptr.cast()))) };
        assert_eq!(&parsed[1..], args.as_slice());
        let mut invalid = Command::new("tool");
        invalid.arg("x\0y");
        assert!(command_line(&invalid).is_err());
    }

    #[test]
    fn cancellation_is_deferred_for_irreversible_stages_but_timeout_is_not() {
        assert!(interrupted(true, false, Duration::from_secs(1)).is_none());
        assert_eq!(
            interrupted(true, true, Duration::from_secs(1))
                .unwrap()
                .kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(
            interrupted(false, false, Duration::from_secs(900))
                .unwrap()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }
}
