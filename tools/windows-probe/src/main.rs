//! Finds out how the ssh server of Windows treats what it starts. A prototype,
//! which goes once the runner itself is tested there.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{env, fs, mem, ptr, thread};

use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::Storage::FileSystem::GetFileType;
use windows_sys::Win32::System::Console::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::*;

fn info() -> String {
    unsafe {
        let mut in_job = 0;
        IsProcessInJob(GetCurrentProcess(), ptr::null_mut(), &mut in_job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = mem::zeroed();
        let ok = QueryInformationJobObject(
            ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            (&raw mut limits).cast(),
            size_of_val(&limits) as u32,
            ptr::null_mut(),
        );
        let flags = limits.BasicLimitInformation.LimitFlags;
        let mut session = 0;
        ProcessIdToSessionId(std::process::id(), &mut session);
        let kinds = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|name| GetFileType(GetStdHandle(name)));
        format!(
            "pid={} in_job={in_job} query={ok} flags={flags:#x} kill_on_close={} breakaway_ok={} \
             silent_breakaway={} session={session} std_types={kinds:?} console={} cp={} dir={} \
             home={:?} user={:?}",
            std::process::id(),
            flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0,
            flags & JOB_OBJECT_LIMIT_BREAKAWAY_OK != 0,
            flags & JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK != 0,
            !GetConsoleWindow().is_null(),
            GetConsoleOutputCP(),
            env::current_dir().unwrap().display(),
            env::var("USERPROFILE").ok(),
            env::var("USERNAME").ok(),
        )
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    match args[1].as_str() {
        "info" => println!("{}", info()),
        "echo" => {
            let (mut from, mut to) = (std::io::stdin().lock(), std::io::stdout().lock());
            let mut piece = vec![0; 65536];
            while let Ok(count @ 1..) = from.read(&mut piece) {
                to.write_all(&piece[..count]).unwrap();
                to.flush().unwrap();
            }
        }
        "sink" => {
            let mut from = std::io::stdin().lock();
            let (mut left, mut sum) = (args[2].parse::<usize>().unwrap(), 0_u64);
            let (mut piece, count) = (vec![0; 65536], left);
            while left > 0 {
                let got = from.read(&mut piece).unwrap();
                assert!(got > 0, "{left} are missing");
                sum += piece[..got].iter().map(|byte| u64::from(*byte)).sum::<u64>();
                left -= got;
            }
            std::io::stdout().write_all(format!("{count} {sum}\n").as_bytes()).unwrap();
        }
        "source" => {
            let all: Vec<u8> = (0..args[2].parse::<usize>().unwrap()).map(|n| n as u8).collect();
            std::io::stdout().write_all(&all).unwrap();
        }
        "sleep" => {
            for beat in 0..300 {
                let _ = fs::write(&args[2], format!("{beat} {}", info()));
                thread::sleep(Duration::from_millis(200));
            }
        }
        "stay" => {
            for name in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                // Otherwise the connection lasts as long as the child.
                unsafe { SetHandleInformation(GetStdHandle(name), HANDLE_FLAG_INHERIT, 0) };
            }
            let own = env::current_exe().unwrap();
            let base = CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS;
            let quiet = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
            let flags = match args[2].as_str() {
                "plain" => base,
                "breakaway" => base | CREATE_BREAKAWAY_FROM_JOB,
                "quiet" => quiet | CREATE_BREAKAWAY_FROM_JOB,
                "cim" => {
                    let line = format!("\"{}\" sleep \"{}\"", own.display(), args[3]);
                    let script = format!(
                        "$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create \
                         -Arguments @{{CommandLine='{line}'}}; \"$($r.ReturnValue) $($r.ProcessId)\""
                    );
                    let start = std::time::Instant::now();
                    let out = Command::new("powershell")
                        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                        .stdin(Stdio::null())
                        .output()
                        .unwrap();
                    println!("cim: {:?} {out:?}", start.elapsed());
                    return;
                }
                _ => panic!(),
            };
            let child = Command::new(own)
                .args(["sleep", &args[3]])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(flags)
                .spawn();
            match child {
                Ok(child) => println!("{}: started {}", args[2], child.id()),
                Err(error) => println!("{}: {error}", args[2]),
            }
        }
        _ => panic!(),
    }
}
