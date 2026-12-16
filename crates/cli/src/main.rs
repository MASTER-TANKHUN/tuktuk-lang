use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
usage:
  tuktuk run <file.tuk>     run a program
  tuktuk profile <file.tuk> run with per-function CPU statistics on stderr
  tuktuk check <file.tuk>   find all mistakes without running (--json for tools and AI)
  tuktuk build <file.tuk>   make one .exe that runs anywhere
  tuktuk guide              the whole language in one page
  tuktuk explain [error]    why an error happens and how to fix it
  tuktuk version";

const GUIDE: &str = include_str!("../guide.txt");

/// `tuktuk build` writes a copy of this program followed by: the source, the file name,
/// the length of each as 8 bytes, and this marker.
const MARKER: &[u8; 8] = b"TUKTUK01";
const FOOTER: usize = 24;

fn main() -> ExitCode {
    match bundled_program() {
        Ok(None) => {}
        Ok(Some((name, source))) => return run(&name, &source),
        Err(error) => return fail(&format!("this program can't read itself: {error}")),
    }
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["version"] => {
            println!("tuktuk {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["guide"] => {
            print!("{GUIDE}");
            ExitCode::SUCCESS
        }
        ["explain"] => {
            for topic in tuktuk_lang::TOPICS {
                println!("{:22}{}", topic.name, topic.tip);
            }
            ExitCode::SUCCESS
        }
        ["explain", name] => explain(name),
        ["check", "--json", file] => match std::fs::read_to_string(file) {
            Ok(source) => check_json(file, &source),
            Err(error) => {
                let path = tuktuk_lang::json_text(file);
                let message = tuktuk_lang::json_text(&format!("can't read {file}: {error}"));
                println!(
                    r#"{{"ok": false, "errors": [{{"code": "read-file", "file": {path}, "message": {message}, "help": "Check the path and save the source as UTF-8.", "line": null, "column": null, "source": null}}]}}"#
                );
                ExitCode::FAILURE
            }
        },
        [command @ ("run" | "profile" | "check" | "build"), file] => {
            let source = match std::fs::read_to_string(file) {
                Ok(source) => source,
                Err(error) => return fail(&format!("can't read {file}: {error}")),
            };
            match command {
                "run" => run(file, &source),
                "profile" => match tuktuk_lang::profile(file, &source) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(errors) => report(&errors, file, &source),
                },
                "check" => match tuktuk_lang::check(&source) {
                    Ok(()) => {
                        println!("{file}: ok");
                        ExitCode::SUCCESS
                    }
                    Err(errors) => report(&errors, file, &source),
                },
                _ => build(file, &source),
            }
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn fail(message: &str) -> ExitCode {
    eprintln!("error: {message}");
    ExitCode::FAILURE
}

fn report(errors: &[tuktuk_lang::Error], file: &str, source: &str) -> ExitCode {
    let shown: Vec<String> = errors.iter().map(|error| error.render(file, source)).collect();
    eprint!("{}", shown.join("\n"));
    if errors.len() > 1 {
        eprintln!("\nfound {} mistakes", errors.len());
    }
    ExitCode::FAILURE
}

fn check_json(file: &str, source: &str) -> ExitCode {
    let errors = tuktuk_lang::check(source).err().unwrap_or_default();
    use io::Write;
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut emit = || -> io::Result<()> {
        write!(out, "{{\"ok\": {}, \"errors\": [", errors.is_empty())?;
        for (i, error) in errors.iter().enumerate() {
            if i != 0 {
                out.write_all(b", ")?;
            }
            out.write_all(error.to_json(file, source).as_bytes())?;
        }
        writeln!(out, "]}}")?;
        out.flush()
    };
    if emit().is_err() {
        return ExitCode::FAILURE;
    }
    if errors.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn explain(name: &str) -> ExitCode {
    let Some(topic) = tuktuk_lang::TOPICS.iter().find(|topic| topic.name == name) else {
        let similar = tuktuk_lang::TOPICS.iter().filter(|t| t.name.contains(name) || name.contains(t.name));
        let similar: Vec<&str> = similar.map(|topic| topic.name).collect();
        let similar = if similar.is_empty() { String::new() } else { format!(", did you mean {}?", similar.join(" or ")) };
        return fail(&format!("there is no error called {name}{similar}\nsee all of them with: tuktuk explain"));
    };
    let indent = |code: &str| code.lines().map(|line| format!("    {line}\n")).collect::<String>();
    print!(
        "{}\n\n{}\n\nWrong:\n\n{}\nRight:\n\n{}",
        topic.name,
        topic.why,
        indent(topic.wrong),
        indent(topic.right)
    );
    ExitCode::SUCCESS
}

fn run(file: &str, source: &str) -> ExitCode {
    match tuktuk_lang::run(file, source) {
        Ok(()) => ExitCode::SUCCESS,
        Err(errors) => report(&errors, file, source),
    }
}

fn build(file: &str, source: &str) -> ExitCode {
    if let Err(errors) = tuktuk_lang::check(source) {
        return report(&errors, file, source);
    }
    let output = Path::new(file).with_extension(std::env::consts::EXE_EXTENSION);
    if output == Path::new(file) || same_file(&output, Path::new(file)) {
        return fail("the program would replace its own source, so give the source a .tuk ending");
    }
    let name = Path::new(file).file_name().unwrap_or_default().to_string_lossy();
    // The finished program appears in one step, so a failure can't leave half of one behind.
    // A fixed-size sibling also works when the source already uses the full
    // filename limit. Only clean up a temporary file that this build created.
    let unfinished = output.with_file_name(format!(".tuktuk-{}.tmp", std::process::id()));
    let mut temp = match File::options().write(true).create_new(true).open(&unfinished) {
        Ok(f) => f,
        Err(e) => return fail(&format!("can't create {}: {e}", unfinished.display())),
    };
    let write = || -> io::Result<()> {
        let mut compiler = File::open(std::env::current_exe()?)?;
        io::copy(&mut compiler, &mut temp)?;
        #[cfg(unix)]
        temp.set_permissions(compiler.metadata()?.permissions())?;
        let mut end = Vec::new();
        end.extend(source.as_bytes());
        end.extend(name.as_bytes());
        end.extend((source.len() as u64).to_le_bytes());
        end.extend((name.len() as u64).to_le_bytes());
        end.extend(MARKER);
        io::Write::write_all(&mut temp, &end)?;
        drop(temp);
        std::fs::rename(&unfinished, &output)
    };
    match write() {
        Ok(()) => {
            println!("made {}", output.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _ = std::fs::remove_file(&unfinished);
            if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied {
                return fail(&format!("can't replace {}: {error}. Close the running app and check write permissions.", output.display()));
            }
            fail(&format!("can't write {}: {error}", output.display()))
        }
    }
}

/// Whether two names lead to one file, as `app.exe` and `app.EXE` do on Windows.
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The name and source added by `tuktuk build`, if this program has them.
fn bundled_program() -> io::Result<Option<(String, String)>> {
    let mut exe = File::open(std::env::current_exe()?)?;
    let size = exe.seek(SeekFrom::End(0))?;
    let mut footer = [0; FOOTER];
    exe.seek(SeekFrom::End(-(FOOTER as i64)))?;
    exe.read_exact(&mut footer)?;
    if footer[16..] != *MARKER {
        return Ok(None);
    }
    let length = |at: usize| u64::from_le_bytes(footer[at..at + 8].try_into().expect("8 bytes"));
    let damaged = || io::Error::new(io::ErrorKind::InvalidData, "the file is damaged");
    let added = length(0).checked_add(length(8)).and_then(|n| n.checked_add(FOOTER as u64));
    let start = added.and_then(|n| size.checked_sub(n)).ok_or_else(damaged)?;
    exe.seek(SeekFrom::Start(start))?;
    let mut text = |length: u64| {
        let mut bytes = vec![0; length as usize];
        exe.read_exact(&mut bytes)?;
        String::from_utf8(bytes).map_err(|_| damaged())
    };
    let source = text(length(0))?;
    let name = text(length(8))?;
    Ok(Some((name, source)))
}
