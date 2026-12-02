use super::{mpsc, ui, workspace, App, Context, Path, TryRecvError};

fn probe(language: &str) -> Option<(&'static str, &'static [&'static str])> {
    match language {
        "PHP" => Some(("php", &["-r", "echo PHP_VERSION;"])),
        "Rust" => Some(("rustc", &["--version"])),
        "Go" => Some(("go", &["env", "GOVERSION"])),
        "Python" => Some(("python3", &["--version"])),
        "JavaScript" | "JavaScript JSX" | "TypeScript" | "TypeScript JSX" => {
            Some(("node", &["--version"]))
        }
        _ => None,
    }
}

pub fn parse(output: &str) -> Option<String> {
    output.split_whitespace().find_map(|token| {
        let token = token.trim_start_matches("go").trim_start_matches('v');
        let mut parts = token.split('.');
        let major = parts.next()?;
        let minor = parts.next()?;
        let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
        let minor: String = minor.chars().take_while(char::is_ascii_digit).collect();
        (digits(major) && digits(&minor)).then(|| format!("{major}.{minor}"))
    })
}

impl App {
    pub(super) fn language_label(&self, path: &Path) -> String {
        let language = ui::statusbar::language_name(path);
        let Some((program, _)) = probe(&language) else {
            return language;
        };
        match self.runtimes.get(program).cloned().flatten() {
            Some(version) if program == "node" => format!("{language} · Node {version}"),
            Some(version) => format!("{language} {version}"),
            None => language,
        }
    }

    pub(super) fn poll_runtimes(&mut self, ctx: &Context) {
        self.runtime_jobs.retain(|rx| match rx.try_recv() {
            Ok((program, version)) => {
                self.runtimes.insert(program, version);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        let (Some(tab), Some(workspace)) =
            (self.active.map(|index| &self.tabs[index]), &self.workspace)
        else {
            return;
        };
        let Some((program, args)) = probe(&ui::statusbar::language_name(&tab.relative)) else {
            return;
        };
        if self.runtimes.contains_key(program) {
            return;
        }
        self.runtimes.insert(program, None);
        let root = workspace.root().to_path_buf();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let version = workspace::tool(program)
                .args(args)
                .current_dir(root)
                .stdin(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| parse(&String::from_utf8_lossy(&output.stdout)));
            let _ = tx.send((program, version));
            ctx.request_repaint();
        });
        self.runtime_jobs.push(rx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_from_tool_output() {
        assert_eq!(parse("8.3.6").as_deref(), Some("8.3"));
        assert_eq!(
            parse("rustc 1.92.0 (ded5c06cf 2025-12-08)").as_deref(),
            Some("1.92")
        );
        assert_eq!(parse("go1.23.4\n").as_deref(), Some("1.23"));
        assert_eq!(parse("Python 3.12.3").as_deref(), Some("3.12"));
        assert_eq!(parse("v22.11.0").as_deref(), Some("22.11"));
        assert_eq!(parse("no version here"), None);
    }
}
