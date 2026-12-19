use super::{run, sdk, Status, QUERY_TIMEOUT};
use std::{
    env,
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    ptr::null,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        Threading::{WaitForSingleObject, CREATE_NO_WINDOW},
    },
};

const MODE: &str = "--everything-worker";
const UNAVAILABLE: i32 = 2;
const MISSING_SDK: i32 = 3;

/// Called before the GUI's single-instance check. Only the SDK path and result
/// limit are arguments; the search text and results travel in anonymous pipes.
pub fn worker_exit_code() -> Option<i32> {
    let mut args = env::args_os();
    if args.nth(1).as_deref()? != MODE {
        return None;
    }
    let (Some(dll), Some(limit)) = (args.next(), args.next()) else {
        return Some(1);
    };
    let Some(limit) = limit.to_str().and_then(|s| s.parse::<u32>().ok()) else {
        return Some(1);
    };
    let mut query = String::new();
    if limit == 0
        || io::stdin().read_to_string(&mut query).is_err()
        || query.trim().is_empty()
        || query.contains('\0')
    {
        return Some(1);
    }
    let dll = Path::new(&dll);
    if !sdk::local_sdk(dll) {
        return Some(MISSING_SDK);
    }
    let mut out = BufWriter::new(io::stdout().lock());
    Some(match run(&crate::wide(&query), limit, dll, &mut out) {
        Ok(()) if out.flush().is_ok() => 0,
        Err(Status::Unavailable) => UNAVAILABLE,
        Err(Status::MissingSdk) => MISSING_SDK,
        _ => 1,
    })
}

// Losing the GUI (including while the SDK is hung) closes the last job handle.
// The child cannot enter the SDK before assignment: it needs our stdin first.
fn query_job() -> io::Result<OwnedHandle> {
    unsafe {
        let handle = CreateJobObjectW(null(), null());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(handle);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

fn wait(child: &mut Child, job: OwnedHandle, timeout: Duration) -> Result<(), Status> {
    let handle = child.as_raw_handle();
    let result = unsafe { WaitForSingleObject(handle, timeout.as_millis() as u32) };
    // Close the entire job before joining the pipe thread. This releases both
    // pipe ends even on timeout, an SDK crash or an inherited child handle.
    drop(job);
    match result {
        WAIT_OBJECT_0 => match child.try_wait().ok().flatten().and_then(|s| s.code()) {
            Some(0) => Ok(()),
            Some(UNAVAILABLE) => Err(Status::Unavailable),
            Some(MISSING_SDK) => Err(Status::MissingSdk),
            _ => Err(Status::Failed),
        },
        WAIT_TIMEOUT => Err(Status::Timeout),
        _ => Err(Status::Failed),
    }
}

fn paths(mut input: impl BufRead, limit: u32) -> io::Result<Vec<String>> {
    let mut results = Vec::new();
    loop {
        let mut bytes = Vec::new();
        if input.read_until(0, &mut bytes)? == 0 {
            return Ok(results);
        }
        if bytes.pop() != Some(0) || bytes.is_empty() || results.len() >= limit as usize {
            return Err(io::ErrorKind::InvalidData.into());
        }
        results.push(String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData)?);
    }
}

pub(super) fn search(query: &str, limit: u32, dll: &Path) -> Result<Vec<String>, Status> {
    let started = Instant::now();
    let job = query_job().map_err(|_| Status::Failed)?;
    let mut child = Command::new(env::current_exe().map_err(|_| Status::Failed)?)
        .arg(MODE)
        .arg(dll)
        .arg(limit.to_string())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Status::Failed)?;
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        let _ = child.kill();
        return Err(Status::Failed);
    }
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    // Drain concurrently: either the exclusion expression or the result list
    // may exceed the pipe buffer. Never publish partial results on failure.
    thread::scope(|scope| {
        let pipe = thread::Builder::new()
            .spawn_scoped(scope, move || {
                stdin.write_all(query.as_bytes())?;
                drop(stdin);
                paths(BufReader::new(stdout), limit)
            })
            .map_err(|_| Status::Failed)?;
        wait(
            &mut child,
            job,
            QUERY_TIMEOUT.saturating_sub(started.elapsed()),
        )?;
        pipe.join()
            .map_err(|_| Status::Failed)?
            .map_err(|_| Status::Failed)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_matches_and_multiline_unicode_are_distinct_from_corrupt_output() {
        assert_eq!(paths(&b""[..], 1).unwrap(), Vec::<String>::new());
        let list = "C:\\资料\n目录\0D:\\二\0";
        assert_eq!(
            paths(list.as_bytes(), 2).unwrap(),
            ["C:\\资料\n目录", "D:\\二"]
        );
        assert!(paths(list.as_bytes(), 1).is_err());
        assert!(paths(&b"first\0partial"[..], 2).is_err());
        assert!(paths(&b"\xff\0"[..], 1).is_err());
    }

    #[test]
    fn timeout_releases_a_blocked_process_and_the_next_wait_succeeds() {
        // Both processes wait on stdin until assigned. Leave the first blocked
        // and supply a complete line to the second.
        for (timeout, expected) in [
            (Duration::from_millis(50), Err(Status::Timeout)),
            (QUERY_TIMEOUT, Ok(())),
        ] {
            let job = query_job().unwrap();
            let mut child = Command::new("cmd.exe")
                .args(["/d", "/q", "/c", "set /p input="])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            assert_ne!(
                unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) },
                0
            );
            if expected.is_ok() {
                child.stdin.take().unwrap().write_all(b"ready\r\n").unwrap();
            }
            assert_eq!(wait(&mut child, job, timeout), expected);
            assert_eq!(
                unsafe { WaitForSingleObject(child.as_raw_handle(), 1000) },
                WAIT_OBJECT_0
            );
        }
    }
}
