//! `crux init` -- scaffold a new Crux project from a template.
//!
//! Three templates are available: a pipeline-only project for the `crux`
//! binary, a Rust application embedding `crux-script`, and a Rust agent built
//! with `#[crux::agent]`. Existing files are merged: overwritten with
//! `--force`, confirmed per file interactively, and skipped otherwise.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

/// Project templates offered by `crux init`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Template {
    /// A pipeline-only project for the crux binary
    Pipeline,
    /// A Rust application embedding crux-script
    RustApp,
    /// A Rust agent built with #[crux::agent]
    Agent,
}

/// One file a template writes: destination path relative to the project root
/// and its (unrendered) contents.
struct TemplateFile {
    path: &'static str,
    contents: &'static str,
}

const PIPELINE_TEMPLATE: &[TemplateFile] = &[
    TemplateFile {
        path: "pipelines/hello.crux",
        contents: include_str!("../../../templates/pipeline/pipelines/hello.crux.tmpl"),
    },
    TemplateFile {
        path: ".crux/policy.json",
        contents: include_str!("../../../templates/pipeline/.crux/policy.json.tmpl"),
    },
    TemplateFile {
        path: "tests/fixtures/hello.json",
        contents: include_str!("../../../templates/pipeline/tests/fixtures/hello.json.tmpl"),
    },
    TemplateFile {
        path: "README.md",
        contents: include_str!("../../../templates/pipeline/README.md.tmpl"),
    },
    TemplateFile {
        path: ".gitignore",
        contents: include_str!("../../../templates/pipeline/.gitignore.tmpl"),
    },
];

const RUST_APP_TEMPLATE: &[TemplateFile] = &[
    TemplateFile {
        path: "Cargo.toml",
        contents: include_str!("../../../templates/rust-app/Cargo.toml.tmpl"),
    },
    TemplateFile {
        path: "src/main.rs",
        contents: include_str!("../../../templates/rust-app/src/main.rs.tmpl"),
    },
    TemplateFile {
        path: "pipelines/main.crux",
        contents: include_str!("../../../templates/rust-app/pipelines/main.crux.tmpl"),
    },
    TemplateFile {
        path: ".crux/policy.json",
        contents: include_str!("../../../templates/rust-app/.crux/policy.json.tmpl"),
    },
    TemplateFile {
        path: "tests/smoke.rs",
        contents: include_str!("../../../templates/rust-app/tests/smoke.rs.tmpl"),
    },
    TemplateFile {
        path: "tests/fixtures/input.json",
        contents: include_str!("../../../templates/rust-app/tests/fixtures/input.json.tmpl"),
    },
    TemplateFile {
        path: "README.md",
        contents: include_str!("../../../templates/rust-app/README.md.tmpl"),
    },
    TemplateFile {
        path: ".gitignore",
        contents: include_str!("../../../templates/rust-app/.gitignore.tmpl"),
    },
];

const AGENT_TEMPLATE: &[TemplateFile] = &[
    TemplateFile {
        path: "Cargo.toml",
        contents: include_str!("../../../templates/agent/Cargo.toml.tmpl"),
    },
    TemplateFile {
        path: "src/lib.rs",
        contents: include_str!("../../../templates/agent/src/lib.rs.tmpl"),
    },
    TemplateFile {
        path: "src/main.rs",
        contents: include_str!("../../../templates/agent/src/main.rs.tmpl"),
    },
    TemplateFile {
        path: "tests/agent.rs",
        contents: include_str!("../../../templates/agent/tests/agent.rs.tmpl"),
    },
    TemplateFile {
        path: "README.md",
        contents: include_str!("../../../templates/agent/README.md.tmpl"),
    },
    TemplateFile {
        path: ".gitignore",
        contents: include_str!("../../../templates/agent/.gitignore.tmpl"),
    },
];

impl Template {
    fn files(self) -> &'static [TemplateFile] {
        match self {
            Self::Pipeline => PIPELINE_TEMPLATE,
            Self::RustApp => RUST_APP_TEMPLATE,
            Self::Agent => AGENT_TEMPLATE,
        }
    }

    fn has_fixtures(self) -> bool {
        matches!(self, Self::Pipeline | Self::RustApp)
    }
}

/// Resolved command-line options for `crux init`.
pub struct InitOptions {
    pub path: String,
    pub template: Option<Template>,
    pub name: Option<String>,
    pub force: bool,
    /// `Some(false)` for `--no-editor`; `None` asks interactively or defaults on.
    pub editor: Option<bool>,
    /// `Some(false)` for `--no-fixtures`; `None` asks interactively or defaults on.
    pub fixtures: Option<bool>,
    pub yes: bool,
}

/// Entry point for `crux init`.
pub fn cmd_init(options: InitOptions) {
    let interactive = !options.yes && std::io::stdin().is_terminal();
    let mut reader = std::io::BufReader::new(std::io::stdin());
    let mut writer = std::io::stdout();
    match run(options, &mut reader, &mut writer, interactive) {
        Ok(summary) => {
            if let Err(error) = print_summary(&mut writer, &summary) {
                eprintln!("failed to report init results: {error}");
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("failed to initialize: {error}");
            std::process::exit(1);
        }
    }
}

#[derive(Debug, Default)]
struct Summary {
    created: Vec<PathBuf>,
    overwritten: Vec<PathBuf>,
    skipped: Vec<PathBuf>,
    unchanged: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BulkChoice {
    Ask,
    All,
    SkipRest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Overwrite,
    Skip,
}

fn run(
    options: InitOptions,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    interactive: bool,
) -> std::io::Result<Summary> {
    let root = PathBuf::from(&options.path);
    if root.exists() && !root.is_dir() {
        return Err(invalid(format!("{} is not a directory", root.display())));
    }

    let template = resolve_template(options.template, reader, writer, interactive)?;
    let name = resolve_name(options.name, template, &root, reader, writer, interactive)?;
    let editor = resolve_bool(
        options.editor,
        "Add editor schema and settings?",
        reader,
        writer,
        interactive,
        true,
    )?;
    let fixtures = if template.has_fixtures() {
        resolve_bool(
            options.fixtures,
            "Add test fixtures?",
            reader,
            writer,
            interactive,
            true,
        )?
    } else {
        false
    };

    let mut files: Vec<(String, String)> = template
        .files()
        .iter()
        .filter(|file| fixtures || !file.path.starts_with("tests/fixtures/"))
        .map(|file| (file.path.to_string(), render(file.contents, &name)))
        .collect();
    if editor {
        files.extend(editor_files()?);
    }

    let mut scaffolder = Scaffolder {
        root: &root,
        force: options.force,
        interactive,
        bulk: BulkChoice::Ask,
        reader,
        writer,
        summary: Summary::default(),
    };
    for (relative, contents) in files {
        scaffolder.write(&relative, &contents)?;
    }
    Ok(scaffolder.summary)
}

fn resolve_template(
    template: Option<Template>,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    interactive: bool,
) -> std::io::Result<Template> {
    match template {
        Some(template) => Ok(template),
        None if interactive => prompt_template(reader, writer),
        None => Err(invalid(
            "no template selected; pass --template <pipeline|rust-app|agent> or run in a terminal",
        )),
    }
}

fn resolve_name(
    name: Option<String>,
    template: Template,
    root: &Path,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    interactive: bool,
) -> std::io::Result<String> {
    if let Some(name) = name {
        validate_name(&name)?;
        return Ok(name);
    }
    let suggested = project_name(root);
    if interactive && matches!(template, Template::RustApp | Template::Agent) {
        prompt_name(reader, writer, &suggested)
    } else {
        Ok(suggested)
    }
}

fn resolve_bool(
    value: Option<bool>,
    question: &str,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    interactive: bool,
    default: bool,
) -> std::io::Result<bool> {
    match value {
        Some(value) => Ok(value),
        None if interactive => prompt_bool(reader, writer, question, default),
        None => Ok(default),
    }
}

fn render(contents: &str, name: &str) -> String {
    contents
        .replace("{{name}}", name)
        .replace("{{crate_ident}}", &name.replace('-', "_"))
        .replace("{{version}}", env!("CARGO_PKG_VERSION"))
}

fn editor_files() -> std::io::Result<Vec<(String, String)>> {
    let files = super::schema::editor_config_files().map_err(std::io::Error::other)?;
    Ok(files
        .into_iter()
        .map(|(path, contents)| (path.to_string(), contents))
        .collect())
}

fn project_name(root: &Path) -> String {
    let raw = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| {
            std::env::current_dir().ok().and_then(|dir| {
                dir.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
        })
        .unwrap_or_else(|| "crux-app".to_string());
    sanitize_name(&raw)
}

fn sanitize_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_dash = false;
    for character in raw.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
            last_was_dash = false;
        } else if !last_was_dash && !out.is_empty() {
            out.push('-');
            last_was_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("crux-app");
    }
    if out.starts_with(|character: char| character.is_ascii_digit()) {
        out.insert_str(0, "crux-");
    }
    out
}

fn validate_name(name: &str) -> std::io::Result<()> {
    let starts_valid = name
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic());
    let rest_valid = name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_');
    if !starts_valid || !rest_valid {
        return Err(invalid(format!(
            "invalid name '{name}': start with a letter and use letters, digits, '-' or '_'"
        )));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message.into())
}

/// Writes scaffold files into one project root, applying the merge policy.
struct Scaffolder<'a, R: BufRead, W: Write> {
    root: &'a Path,
    force: bool,
    interactive: bool,
    bulk: BulkChoice,
    reader: &'a mut R,
    writer: &'a mut W,
    summary: Summary,
}

impl<R: BufRead, W: Write> Scaffolder<'_, R, W> {
    fn write(&mut self, relative: &str, contents: &str) -> std::io::Result<()> {
        let relative_path = Path::new(relative);
        let full = self.root.join(relative_path);

        if full.exists() {
            if full.is_dir() {
                return Err(invalid(format!("{} is a directory", full.display())));
            }
            if std::fs::read(&full)? == contents.as_bytes() {
                self.summary.unchanged.push(relative_path.to_path_buf());
                return Ok(());
            }
            let decision = if self.force {
                Decision::Overwrite
            } else if self.interactive {
                confirm_overwrite(self.reader, self.writer, relative_path, &mut self.bulk)?
            } else {
                Decision::Skip
            };
            return match decision {
                Decision::Overwrite => {
                    std::fs::write(&full, contents)?;
                    self.summary.overwritten.push(relative_path.to_path_buf());
                    Ok(())
                }
                Decision::Skip => {
                    self.summary.skipped.push(relative_path.to_path_buf());
                    Ok(())
                }
            };
        }

        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&full, contents)?;
        self.summary.created.push(relative_path.to_path_buf());
        Ok(())
    }
}

fn confirm_overwrite(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    path: &Path,
    bulk: &mut BulkChoice,
) -> std::io::Result<Decision> {
    match bulk {
        BulkChoice::All => return Ok(Decision::Overwrite),
        BulkChoice::SkipRest => return Ok(Decision::Skip),
        BulkChoice::Ask => {}
    }
    loop {
        let question = format!(
            "overwrite {}? [y/N/a/s] (a = all, s = skip rest) ",
            path.display()
        );
        match prompt_line(reader, writer, &question)? {
            None => return Ok(Decision::Skip),
            Some(answer) => match answer.to_ascii_lowercase().as_str() {
                "" | "n" | "no" => return Ok(Decision::Skip),
                "y" | "yes" => return Ok(Decision::Overwrite),
                "a" | "all" => {
                    *bulk = BulkChoice::All;
                    return Ok(Decision::Overwrite);
                }
                "s" | "skip" => {
                    *bulk = BulkChoice::SkipRest;
                    return Ok(Decision::Skip);
                }
                _ => writeln!(writer, "please answer y, n, a or s")?,
            },
        }
    }
}

fn prompt_template(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
) -> std::io::Result<Template> {
    loop {
        let question = "Template [1] pipeline, [2] rust-app, [3] agent: ";
        match prompt_line(reader, writer, question)? {
            None => return Err(invalid("no template selected")),
            Some(answer) => match answer.to_ascii_lowercase().as_str() {
                "" => continue,
                "1" | "pipeline" => return Ok(Template::Pipeline),
                "2" | "rust-app" | "rust_app" | "rustapp" => return Ok(Template::RustApp),
                "3" | "agent" => return Ok(Template::Agent),
                other => writeln!(writer, "unknown template '{other}'")?,
            },
        }
    }
}

fn prompt_name(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    default: &str,
) -> std::io::Result<String> {
    loop {
        let question = format!("Package name [{default}]: ");
        match prompt_line(reader, writer, &question)? {
            None => return Ok(default.to_string()),
            Some(answer) if answer.is_empty() => return Ok(default.to_string()),
            Some(answer) => match validate_name(&answer) {
                Ok(()) => return Ok(answer),
                Err(error) => writeln!(writer, "{error}")?,
            },
        }
    }
}

fn prompt_bool(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    question: &str,
    default: bool,
) -> std::io::Result<bool> {
    let hint = if default { "[Y/n]" } else { "[y/N]" };
    loop {
        match prompt_line(reader, writer, &format!("{question} {hint} "))? {
            None => return Ok(default),
            Some(answer) => match answer.to_ascii_lowercase().as_str() {
                "" => return Ok(default),
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => writeln!(writer, "please answer y or n")?,
            },
        }
    }
}

fn prompt_line(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    question: &str,
) -> std::io::Result<Option<String>> {
    write!(writer, "{question}")?;
    writer.flush()?;
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}

fn print_summary(writer: &mut impl Write, summary: &Summary) -> std::io::Result<()> {
    for path in &summary.created {
        writeln!(writer, "created    {}", path.display())?;
    }
    for path in &summary.overwritten {
        writeln!(writer, "overwrote  {}", path.display())?;
    }
    for path in &summary.skipped {
        writeln!(writer, "skipped    {}", path.display())?;
    }
    for path in &summary.unchanged {
        writeln!(writer, "unchanged  {}", path.display())?;
    }
    writeln!(
        writer,
        "{} created, {} overwritten, {} skipped, {} unchanged",
        summary.created.len(),
        summary.overwritten.len(),
        summary.skipped.len(),
        summary.unchanged.len()
    )?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn options(root: &Path, template: Option<Template>) -> InitOptions {
        InitOptions {
            path: root.display().to_string(),
            template,
            name: None,
            force: false,
            editor: Some(false),
            fixtures: Some(false),
            yes: false,
        }
    }

    fn run_scripted(
        options: InitOptions,
        script: &str,
        interactive: bool,
    ) -> std::io::Result<Summary> {
        let mut reader = Cursor::new(script.as_bytes().to_vec());
        let mut writer = Vec::new();
        run(options, &mut reader, &mut writer, interactive)
    }

    #[test]
    fn non_interactive_init_requires_a_template() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        let error = run_scripted(options(&root, None), "", false).unwrap_err();
        assert!(error.to_string().contains("--template"), "{error}");
        assert!(!root.exists(), "nothing should be written");
    }

    #[test]
    fn pipeline_template_writes_a_loadable_pipeline() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("demo");
        let summary = run_scripted(options(&root, Some(Template::Pipeline)), "", false).unwrap();
        assert!(!summary.created.is_empty());
        let pipeline = std::fs::read_to_string(root.join("pipelines/hello.crux")).unwrap();
        crux_script::load(&pipeline).expect("scaffolded pipeline parses");
    }

    #[test]
    fn existing_files_are_skipped_without_force_and_replaced_with_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("demo");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("README.md"), "keep me").unwrap();

        let summary = run_scripted(options(&root, Some(Template::Pipeline)), "", false).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("README.md")).unwrap(),
            "keep me"
        );
        assert!(
            summary
                .skipped
                .iter()
                .any(|path| path.ends_with("README.md"))
        );

        let mut forced = options(&root, Some(Template::Pipeline));
        forced.force = true;
        run_scripted(forced, "", false).unwrap();
        assert_ne!(
            std::fs::read_to_string(root.join("README.md")).unwrap(),
            "keep me"
        );
    }

    #[test]
    fn overwrite_prompt_defaults_to_no_and_honours_bulk_answers() {
        let mut reader = Cursor::new(b"a\n".to_vec());
        let mut writer = Vec::new();
        let mut bulk = BulkChoice::Ask;

        let first =
            confirm_overwrite(&mut reader, &mut writer, Path::new("a.rs"), &mut bulk).unwrap();
        assert_eq!(first, Decision::Overwrite);
        assert_eq!(bulk, BulkChoice::All);

        // `All` short-circuits without consuming the exhausted script.
        let second =
            confirm_overwrite(&mut reader, &mut writer, Path::new("b.rs"), &mut bulk).unwrap();
        assert_eq!(second, Decision::Overwrite);

        let mut reader = Cursor::new(b"\n".to_vec());
        let mut bulk = BulkChoice::Ask;
        let default =
            confirm_overwrite(&mut reader, &mut writer, Path::new("c.rs"), &mut bulk).unwrap();
        assert_eq!(default, Decision::Skip);
    }

    #[test]
    fn interactive_wizard_fills_template_name_and_extras() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("demo");
        let mut wizard = options(&root, None);
        wizard.editor = None;
        wizard.fixtures = None;

        // template: rust-app, name: my-app, editor: no, fixtures: no
        run_scripted(wizard, "2\nmy-app\nn\nn\n", true).unwrap();

        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("name = \"my-app\""), "{manifest}");
        assert!(root.join("tests/smoke.rs").is_file());
        assert!(!root.join(".vscode/settings.json").exists());
        assert!(!root.join("tests/fixtures/input.json").exists());
    }

    #[test]
    fn rerunning_init_leaves_identical_files_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("demo");
        run_scripted(options(&root, Some(Template::Pipeline)), "", false).unwrap();

        let summary = run_scripted(options(&root, Some(Template::Pipeline)), "", true).unwrap();
        assert!(summary.created.is_empty());
        assert!(summary.skipped.is_empty());
        assert!(!summary.unchanged.is_empty());
    }

    #[test]
    fn project_names_are_sanitized_from_the_directory() {
        assert_eq!(sanitize_name("My App.v2"), "my-app-v2");
        assert_eq!(sanitize_name("123"), "crux-123");
        assert_eq!(sanitize_name("---"), "crux-app");
    }

    #[test]
    fn agent_template_uses_the_directory_derived_crate_ident() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("my-agent");
        run_scripted(options(&root, Some(Template::Agent)), "", false).unwrap();

        let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
        assert!(main.contains("use my_agent::hello;"), "{main}");
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("name = \"my-agent\""), "{manifest}");
    }
}
