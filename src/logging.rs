use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;

use crate::paths::PATH_PARTY;

static LOGGER: OnceLock<Mutex<File>> = OnceLock::new();

pub fn init() -> io::Result<()> {
    fs::create_dir_all(PATH_PARTY.as_path())?;

    let log_path = PATH_PARTY.join("partydeck.log");
    let old_log_path = PATH_PARTY.join("partydeck_old.log");

    if log_path.exists() {
        fs::rename(&log_path, &old_log_path)?;
    }

    let _ = LOGGER.set(Mutex::new(File::create(log_path)?));

    Ok(())
}

pub fn info(line: String) {
    println!("{line}");
    write_line(&line);
}

pub fn error(line: String) {
    eprintln!("{line}");
    write_line(&line);
}

pub fn spawn_logged(cmd: &mut Command, tag: String) -> io::Result<Child> {
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd.spawn()?;

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    spawn_reader(stdout, tag.clone(), false);
    spawn_reader(stderr, tag, true);

    Ok(child)
}

fn spawn_reader(reader: impl io::Read + Send + 'static, tag: String, is_stderr: bool) {
    thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            match line {
                Ok(line) => {
                    let tagged = format!("{tag} {line}");
                    if is_stderr {
                        error(tagged);
                    } else {
                        info(tagged);
                    }
                }
                Err(err) => {
                    error(format!("{tag} failed reading process output: {err}"));
                    break;
                }
            }
        }
    });
}

fn write_line(line: &str) {
    let log_line = sanitize_line(line);

    let Ok(mut file) = LOGGER.get().unwrap().lock() else {
        return;
    };
    let _ = writeln!(file, "{log_line}");
}

fn sanitize_line(line: &str) -> String {
    let mut clean = String::with_capacity(line.len());
    let mut chars = line.chars();

    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => {
                if let Some('[') = chars.next() {
                    for ch in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
            }
            ch if ch == '\t' || !ch.is_control() => clean.push(ch),
            _ => {}
        }
    }

    clean
}

macro_rules! log {
    ($($arg:tt)*) => {
        $crate::logging::info(format!("[partydeck] {}", format_args!($($arg)*)))
    };
}

macro_rules! err {
    ($($arg:tt)*) => {
        $crate::logging::error(format!("[partydeck] {}", format_args!($($arg)*)))
    };
}
