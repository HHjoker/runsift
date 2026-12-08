use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::model::Severity;

#[derive(Debug, Parser)]
#[command(
    name = "runsift",
    version,
    arg_required_else_help = true,
    about = "Turn live runs or historical logs into traceable diagnostic context",
    long_about = "RunSift captures a program or test run, or imports complete historical logs when a problem cannot be reproduced. It extracts high-signal events into a compact local evidence bundle for developers, CI tools, and AI analysis.\n\n`run`, `import`, `inspect`, `context`, `query`, `card`, `cite`, and `mcp` stay local. Only the explicit `analyze` and `investigate` commands invoke a model or an adapter process. RunSift validates that model findings cite evidence from the generated context and never modifies source code or imported logs.",
    after_help = "QUICK START:\n  runsift run -- ./build/unit_tests\n  runsift import --case-id field-4821 /var/log/app.log\n  runsift context .runsift/cases/field-4821 --token-budget 8000\n  runsift cite .runsift/cases/field-4821 evt_1a2b3c4d\n  runsift mcp --bundle .runsift/runs/run_20260802_1234\n\nOUTPUT:\n  `run` creates .runsift/runs/<run_id>/ for a live command.\n  `import` creates .runsift/cases/<case_id>/ for historical evidence.\n  Both contain summary.md plus traceable JSON evidence.\n  `context` stays local; `analyze` explicitly invokes a selected model adapter.\n  `cite` prints the exact bytes behind one evidence ID.\n  `mcp` serves read-only evidence and source tools over MCP stdio.\n\nRun `runsift help <COMMAND>` for options and examples."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(
        about = "Execute a program or test and collect its diagnostic evidence",
        long_about = "Execute exactly one program or test command while capturing stdout, stderr, selected log files, test reports, sanitizer findings, and crash metadata.\n\nRunSift writes an isolated evidence bundle after the command exits and returns the command's original exit code, so failures remain visible in local scripts and CI. A command killed by signal N exits as 128 + N, and RunSift's own failures exit 70, so neither can be mistaken for the wrapped command's status.",
        after_help = "EXAMPLES:\n  Run a test binary:\n    runsift run -- ./build/unit_tests\n\n  Capture spdlog output from CTest:\n    runsift run --log build/logs/app.log -- \\\n      ctest --test-dir build --output-on-failure\n\n  Capture structured CTest results:\n    runsift run --test-report build/ctest.xml -- \\\n      ctest --test-dir build --output-junit build/ctest.xml\n\nThe `--` separator is required. Everything after it is the program and its arguments."
    )]
    Run(RunArgs),

    #[command(
        about = "Import historical log files into a traceable evidence bundle",
        long_about = "Read complete historical log files without executing the original program, preserve source hashes and byte offsets, extract structured events, high-signal patterns, sanitizer findings, and a developer-readable summary.\n\nThis command is local-only and never modifies the supplied logs. Directories include their immediate regular files; pass --recursive to include nested directories.",
        after_help = "EXAMPLES:\n  Import one historical log:\n    runsift import --case-id field-4821 /var/log/app.log\n\n  Import a directory recursively with a custom spdlog profile:\n    runsift import --recursive --log-profile profile.json ./field-logs\n\n  Attach test and debugger evidence:\n    runsift import app.log --test-report gtest.xml --debugger-report gdb.txt\n\nAfter import, open summary.md or run `runsift context <BUNDLE>`."
    )]
    Import(ImportArgs),

    /// Inspect an evidence bundle locally and return JSON.
    Inspect(InspectArgs),

    /// Investigate a bundle through bounded, read-only queries and a local adapter.
    Investigate(InvestigateArgs),

    #[command(
        about = "Build a token-budgeted, citation-ready AI context from a bundle",
        long_about = "Read an existing RunSift evidence bundle, select the highest-signal evidence under an approximate token budget, and generate a stable diagnostic context plus a model prompt.\n\nThis command is local-only. It does not call a model or upload evidence.",
        after_help = "EXAMPLES:\n  Write ai/context.json and ai/prompt.md:\n    runsift context .runsift/runs/run_20260802_1234\n\n  Print machine-readable context for another tool:\n    runsift context .runsift/runs/run_20260802_1234 --stdout\n\nToken counts are deterministic estimates, not provider-specific tokenizer results."
    )]
    Context(ContextArgs),

    #[command(
        about = "Analyze a bundle through an explicit local or OpenAI-compatible adapter",
        long_about = "Reuse the citation-ready context already recorded in the bundle, invoke the selected model adapter, validate the returned JSON, and reject findings or hypotheses that do not cite evidence included in the context. The context digest is verified first; pass --rebuild-context to regenerate it.\n\nNo model is contacted unless this command is explicitly run.",
        after_help = "EXAMPLES:\n  Local command adapter (prompt is sent on stdin):\n    runsift analyze .runsift/runs/<run_id> local -- ollama run qwen3\n\n  OpenAI Responses-compatible endpoint:\n    runsift analyze .runsift/runs/<run_id> openai \\\n      --base-url https://api.openai.com/v1 \\\n      --model <MODEL> --api-key-env OPENAI_API_KEY"
    )]
    Analyze(AnalyzeArgs),

    #[command(
        about = "Print the exact source span behind an evidence ID",
        long_about = "Resolve an evidence ID from a bundle to the artifact bytes that back it, so a human or an agent can verify a claim without trusting the summary.\n\nEvents and diagnostics resolve to the recorded byte range in their source file; patterns, tests, core dumps, debugger reports, and the run itself resolve to their structured record. Output is local text you can paste into a review or a model prompt.",
        after_help = "EXAMPLES:\n  Show the bytes behind one event:\n    runsift cite .runsift/runs/<run_id> evt_1a2b3c4d\n\n  Machine-readable citation for an agent or CI tool:\n    runsift cite .runsift/runs/<run_id> pat_9f8e7d6c --json\n\nEvidence IDs come from ai/context.json, events.jsonl, patterns.json, tests.json, diagnostics.json, or crash.json."
    )]
    Cite(CiteArgs),

    #[command(
        about = "Query an evidence bundle by structured fields and aggregate the result",
        long_about = "Answer a narrow question about a bundle: which error codes appeared, how many distinct orders failed, what one order did from start to finish.\n\nFilters match structured event fields extracted from key=value pairs and JSON lines, so a large log becomes a table you can group instead of text you have to read. This command is local-only and read-only.",
        after_help = "EXAMPLES:\n  Which error codes appeared?\n    runsift query .runsift/cases/field-4821 --group-by field:code\n\n  Follow one order through the run:\n    runsift query .runsift/cases/field-4821 --entity order_id=4821\n\n  What can this log be traced by at all?\n    runsift query .runsift/cases/field-4821 --entities\n\nAn empty result usually means the log carries no structured field for that key; run `--entities` to see what is available."
    )]
    Query(QueryArgs),

    #[command(
        about = "Summarize a bundle as a diagnosis card: symptom, first cause, timeline, impact, gaps",
        long_about = "Compose a deterministic, model-free reading of one bundle: the observed symptom, the entity the failure is anchored on, the first cause candidate, the events leading to it, the impact distribution, and the gaps that limit the conclusion.\n\nThe card also reports whether the log is analyzable at all: how many events carry structured fields, an entity key, and a timestamp. A log with none of those cannot support aggregation, and the card says so instead of producing an impressive-looking summary.",
        after_help = "EXAMPLES:\n  Print the card for a bundle:\n    runsift card .runsift/cases/field-4821\n\n  Machine-readable card for a tool or a model prompt:\n    runsift card .runsift/cases/field-4821 --json\n\n  Anchor on a specific entity:\n    runsift card .runsift/cases/field-4821 --entity order_id=4821\n\nEvery claim carries an evidence ID that `runsift cite` can resolve."
    )]
    Card(CardArgs),

    #[command(
        about = "Compare two bundles: did the failure go away or just move?",
        long_about = "Read two evidence bundles and describe the difference in failures: failing patterns that appeared, disappeared, or changed count, exit codes, failed tests, and the gaps each run reported.\n\nThis command is local-only and deterministic: it does not rerun the program, and identical inputs always produce identical output. Use it to check a fix before merging.",
        after_help = "EXAMPLES:\n  Compare a failing run with the run after a fix:\n    runsift compare .runsift/runs/before .runsift/runs/after\n\n  Gate a CI step on the outcome:\n    runsift compare before after --json | jq -r .outcome\n\nOutcomes: resolved, regressed, improved, worsened, unchanged, indeterminate."
    )]
    Compare(CompareArgs),

    #[command(
        about = "Serve read-only evidence and source tools over MCP stdio",
        long_about = "Run a Model Context Protocol server on stdin/stdout so an agent can query an evidence bundle and read the source files the failure points at.\n\nEvery tool is read-only: nothing is executed, no model is called, and no file is written. Exposed tools: bundle_overview, bundle_context, evidence_cite, evidence_search, evidence_query, diagnosis_card, code_read, code_grep.",
        after_help = "EXAMPLES:\n  Serve one bundle to an MCP client:\n    runsift mcp --bundle .runsift/runs/run_20260802_1234\n\n  Let each tool call name its own bundle:\n    runsift mcp"
    )]
    Mcp(McpArgs),
}

#[derive(Debug, Args)]
pub struct McpArgs {
    /// Default evidence bundle used when a tool call omits the bundle argument.
    #[arg(long, value_name = "PATH")]
    pub bundle: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct InvestigateArgs {
    pub bundle: PathBuf,
    #[arg(long)]
    pub question: String,
    #[arg(long)]
    pub profile: Option<PathBuf>,
    #[arg(long, default_value_t = 6, value_parser = clap::value_parser!(u32).range(1..=12))]
    pub max_rounds: u32,
    /// Local adapter command. Pass it after --.
    #[arg(last = true, required = true, allow_hyphen_values = true)]
    pub command: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct InspectArgs {
    /// Evidence bundle created by run or import.
    pub bundle: PathBuf,

    #[command(subcommand)]
    pub query: InspectQuery,
}

#[derive(Debug, Subcommand)]
pub enum InspectQuery {
    /// Compare final counts across configured stages for one completed batch.
    CheckBatch {
        batch_id: String,
        #[arg(long)]
        profile: PathBuf,
    },
    /// Show the manifest, including sources and recorded coverage.
    Overview,
    /// Search event messages by literal substring, including INFO and unknown levels.
    Search {
        text: String,
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Read a parsed event and its neighbors from the same artifact in bundle order.
    Evidence {
        event_id: String,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(0..=20))]
        around: u32,
    },
}

#[derive(Debug, Args)]
#[command(arg_required_else_help = true)]
pub struct ImportArgs {
    /// Historical log file or directory. May be repeated.
    #[arg(required = true, value_name = "INPUT")]
    pub inputs: Vec<PathBuf>,

    /// Include nested directories when an input is a directory.
    #[arg(long)]
    pub recursive: bool,

    /// JSON profile describing a project-specific spdlog line format.
    #[arg(long = "log-profile", value_name = "PATH", help_heading = "PARSING")]
    pub log_profile: Option<PathBuf>,

    /// Format of the imported log files.
    #[arg(
        long = "log-format",
        value_enum,
        default_value_t = LogFormat::Text,
        value_name = "FORMAT",
        help_heading = "PARSING"
    )]
    pub log_format: LogFormat,

    /// Maximum events kept in the bundle; warnings and errors are kept first.
    #[arg(
        long,
        default_value_t = 200_000,
        value_name = "COUNT",
        help_heading = "LIMITS"
    )]
    pub max_events: usize,

    /// Maximum bytes read from each imported file.
    #[arg(
        long,
        default_value_t = 67_108_864,
        value_name = "BYTES",
        help_heading = "LIMITS"
    )]
    pub max_log_bytes: u64,

    /// Existing CTest, GoogleTest, or JUnit XML report to attach.
    #[arg(
        long = "test-report",
        value_name = "PATH",
        help_heading = "RELATED EVIDENCE"
    )]
    pub test_reports: Vec<PathBuf>,

    /// Existing core dump to describe without copying it.
    #[arg(long = "core", value_name = "PATH", help_heading = "RELATED EVIDENCE")]
    pub core_dumps: Vec<PathBuf>,

    /// Existing GDB or LLDB text report to import.
    #[arg(
        long = "debugger-report",
        value_name = "PATH",
        help_heading = "RELATED EVIDENCE"
    )]
    pub debugger_reports: Vec<PathBuf>,

    /// Stable investigation case ID supplied by a user or ticket system.
    #[arg(long, value_name = "ID", help_heading = "CORRELATION")]
    pub case_id: Option<String>,

    /// Parent directory for generated historical evidence bundles.
    #[arg(short, long, default_value = ".runsift/cases", help_heading = "OUTPUT")]
    pub output: PathBuf,

    /// Keep obvious secrets in the generated bundle.
    #[arg(long, default_value_t = false, help_heading = "OUTPUT")]
    pub no_redact: bool,
}

#[derive(Debug, Args)]
#[command(arg_required_else_help = true)]
pub struct RunArgs {
    /// Log file to snapshot before the command and collect after it exits.
    #[arg(long = "log", value_name = "PATH", help_heading = "EVIDENCE INPUTS")]
    pub logs: Vec<PathBuf>,

    /// JSON profile describing a project-specific spdlog line format.
    #[arg(
        long = "log-profile",
        value_name = "PATH",
        help_heading = "EVIDENCE INPUTS"
    )]
    pub log_profile: Option<PathBuf>,

    /// Format of --log files and captured output.
    #[arg(
        long = "log-format",
        value_enum,
        default_value_t = LogFormat::Text,
        value_name = "FORMAT",
        help_heading = "EVIDENCE INPUTS"
    )]
    pub log_format: LogFormat,

    /// Maximum events kept in the bundle; warnings and errors are kept first.
    #[arg(
        long,
        default_value_t = 200_000,
        value_name = "COUNT",
        help_heading = "LIMITS"
    )]
    pub max_events: usize,

    /// Maximum bytes read from each log source.
    #[arg(
        long,
        default_value_t = 67_108_864,
        value_name = "BYTES",
        help_heading = "LIMITS"
    )]
    pub max_log_bytes: u64,

    /// CTest or GoogleTest JUnit XML report generated by the wrapped command.
    #[arg(
        long = "test-report",
        value_name = "PATH",
        help_heading = "EVIDENCE INPUTS"
    )]
    pub test_reports: Vec<PathBuf>,

    /// Core dump to describe in the evidence bundle.
    #[arg(long = "core", value_name = "PATH", help_heading = "EVIDENCE INPUTS")]
    pub core_dumps: Vec<PathBuf>,

    /// Text report previously generated by GDB or LLDB.
    #[arg(
        long = "debugger-report",
        value_name = "PATH",
        help_heading = "EVIDENCE INPUTS"
    )]
    pub debugger_reports: Vec<PathBuf>,

    /// Stable run ID supplied by a caller or CI system.
    #[arg(long, value_name = "ID", help_heading = "CORRELATION")]
    pub run_id: Option<String>,

    /// Correlate this run with a larger batch.
    #[arg(long, value_name = "ID", help_heading = "CORRELATION")]
    pub batch_id: Option<String>,

    /// Correlate all unscoped evidence with a test case.
    #[arg(long, value_name = "ID", help_heading = "CORRELATION")]
    pub test_id: Option<String>,

    /// Parent directory for generated run bundles.
    #[arg(short, long, default_value = ".runsift/runs", help_heading = "OUTPUT")]
    pub output: PathBuf,

    /// Keep obvious secrets in the generated bundle.
    #[arg(long, default_value_t = false, help_heading = "OUTPUT")]
    pub no_redact: bool,

    /// When to keep the evidence bundle: always, only on failure, or never.
    #[arg(
        long,
        value_enum,
        default_value_t = KeepMode::Always,
        value_name = "MODE",
        help_heading = "OUTPUT"
    )]
    pub keep: KeepMode,

    /// Program and arguments to execute. Must follow the `--` separator.
    #[arg(
        required = true,
        last = true,
        allow_hyphen_values = true,
        value_name = "COMMAND"
    )]
    pub command: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct ContextArgs {
    /// Existing RunSift evidence bundle directory.
    #[arg(value_name = "BUNDLE")]
    pub bundle: PathBuf,

    /// Approximate maximum tokens for the generated model prompt.
    #[arg(long, default_value_t = 8_000, value_name = "TOKENS")]
    pub token_budget: usize,

    /// Context JSON path. Defaults to BUNDLE/ai/context.json.
    #[arg(long, value_name = "PATH", conflicts_with = "stdout")]
    pub output: Option<PathBuf>,

    /// Model prompt path. Defaults to BUNDLE/ai/prompt.md.
    #[arg(long, value_name = "PATH", conflicts_with = "stdout")]
    pub prompt_output: Option<PathBuf>,

    /// Print context JSON to stdout instead of writing files.
    #[arg(long)]
    pub stdout: bool,

    /// Replace existing generated context files.
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct AnalyzeArgs {
    /// Existing RunSift evidence bundle directory.
    #[arg(value_name = "BUNDLE")]
    pub bundle: PathBuf,

    /// Approximate maximum tokens for model input. Defaults to the budget recorded in ai/context.json.
    #[arg(long, value_name = "TOKENS")]
    pub token_budget: Option<usize>,

    /// Rebuild ai/context.json instead of reusing the recorded context.
    #[arg(long)]
    pub rebuild_context: bool,

    /// Validated analysis JSON path. Defaults to BUNDLE/ai/analysis.json.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Replace an existing analysis file.
    #[arg(long)]
    pub force: bool,

    #[command(subcommand)]
    pub adapter: AnalyzeAdapter,
}

#[derive(Debug, Subcommand)]
pub enum AnalyzeAdapter {
    /// Send the prompt to a local process over stdin and read JSON from stdout.
    Local(LocalAdapterArgs),

    /// Call an OpenAI-compatible Responses or Chat Completions endpoint.
    Openai(OpenAiAdapterArgs),
}

#[derive(Debug, Args)]
pub struct LocalAdapterArgs {
    /// Local model command. Must follow the `--` separator.
    #[arg(
        required = true,
        last = true,
        allow_hyphen_values = true,
        value_name = "COMMAND"
    )]
    pub command: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct OpenAiAdapterArgs {
    /// API base URL containing the /responses endpoint.
    #[arg(long, default_value = "https://api.openai.com/v1", value_name = "URL")]
    pub base_url: String,

    /// Model identifier accepted by the endpoint.
    #[arg(long, value_name = "MODEL")]
    pub model: String,

    /// Environment variable containing a bearer token. Omit for unauthenticated local servers.
    #[arg(long, value_name = "NAME")]
    pub api_key_env: Option<String>,

    /// HTTP timeout in seconds.
    #[arg(long, default_value_t = 120, value_name = "SECONDS")]
    pub timeout: u64,

    /// Ask for JSON in the prompt without sending a strict response schema.
    #[arg(long)]
    pub plain_json: bool,

    /// OpenAI-compatible endpoint style.
    #[arg(long, value_enum, default_value_t = OpenAiApi::Responses)]
    pub api: OpenAiApi,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OpenAiApi {
    /// POST /responses using the current OpenAI Responses shape.
    Responses,
    /// POST /chat/completions for compatible servers using the older chat shape.
    ChatCompletions,
}

#[derive(Debug, Args)]
pub struct CiteArgs {
    /// Existing RunSift evidence bundle directory.
    #[arg(value_name = "BUNDLE")]
    pub bundle: PathBuf,

    /// Evidence ID from the bundle: event, pattern, test, diagnostic, core, debugger report, or run.
    #[arg(value_name = "EVIDENCE_ID")]
    pub evidence: String,

    /// Maximum characters of the cited span to print.
    #[arg(long = "max-chars", default_value_t = 6_000, value_name = "CHARS")]
    pub max_chars: usize,

    /// Print the citation as JSON instead of text.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum LogFormat {
    /// Plain text logs: a record starts at a timestamp, a level, or a non-continuation line.
    #[default]
    Text,
    /// JSON lines: one JSON object per line; well-known keys become event fields.
    JsonLines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KeepMode {
    /// Always write the evidence bundle.
    Always,
    /// Write the bundle only when the command fails or is killed by a signal.
    Failure,
    /// Never write the evidence bundle.
    Never,
}

impl KeepMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Failure => "failure",
            Self::Never => "never",
        }
    }
}

#[derive(Debug, Args)]
pub struct QueryArgs {
    /// Evidence bundle created by run or import.
    pub bundle: PathBuf,

    /// Exact match on a structured field, repeatable. `KEY=` requires the key.
    #[arg(long = "field", value_name = "KEY=VALUE", help_heading = "FILTER")]
    pub fields: Vec<String>,

    /// Exact match on an entity key such as order_id, repeatable.
    #[arg(long = "entity", value_name = "KEY=VALUE", help_heading = "FILTER")]
    pub entity: Vec<String>,

    /// Minimum severity to include.
    #[arg(long, value_enum, value_name = "LEVEL", help_heading = "FILTER")]
    pub min_severity: Option<SeverityLevel>,

    /// Literal text the message must contain.
    #[arg(long, value_name = "TEXT", help_heading = "FILTER")]
    pub grep: Option<String>,

    /// Only events timestamped (or, without a timestamp, observed) at or after this RFC 3339 instant.
    #[arg(long, value_name = "RFC3339", help_heading = "FILTER")]
    pub since: Option<String>,

    /// Only events timestamped (or, without a timestamp, observed) at or before this RFC 3339 instant.
    #[arg(long, value_name = "RFC3339", help_heading = "FILTER")]
    pub until: Option<String>,

    /// Bucket matched events: severity, logger, thread, source, pattern, minute, or field:<key>. Repeatable.
    #[arg(long = "group-by", value_name = "SPEC", help_heading = "AGGREGATE")]
    pub group_by: Vec<String>,

    /// List entity keys and their busiest values instead of events; filters still apply.
    #[arg(long, help_heading = "AGGREGATE")]
    pub entities: bool,

    /// Maximum events, groups, and entity values printed (1-100).
    #[arg(
        long,
        default_value_t = 50,
        value_name = "COUNT",
        help_heading = "OUTPUT"
    )]
    pub limit: usize,

    /// Print JSON instead of a text table.
    #[arg(long, help_heading = "OUTPUT")]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct CardArgs {
    /// Evidence bundle created by run or import.
    pub bundle: PathBuf,

    /// Anchor the card on this entity instead of the detected one, repeatable.
    #[arg(long = "entity", value_name = "KEY=VALUE", help_heading = "SCOPE")]
    pub entity: Vec<String>,

    /// A known-good bundle from the same command; patterns it also failed on are marked recurring.
    #[arg(long, value_name = "BUNDLE", help_heading = "SCOPE")]
    pub baseline: Option<PathBuf>,

    /// Print JSON instead of Markdown.
    #[arg(long, help_heading = "OUTPUT")]
    pub json: bool,

    /// Write the Markdown card to this path instead of stdout; conflicts with --json.
    #[arg(
        short,
        long,
        value_name = "PATH",
        conflicts_with = "json",
        help_heading = "OUTPUT"
    )]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct CompareArgs {
    /// The bundle captured before the fix.
    pub before: PathBuf,

    /// The bundle captured after the fix.
    pub after: PathBuf,

    /// Reconcile this batch ID in both bundles and compare its stage counts.
    #[arg(long, value_name = "ID", requires = "profile", help_heading = "BATCH")]
    pub batch: Option<String>,

    /// Batch profile that names the stages; required with --batch.
    #[arg(long, value_name = "PATH", requires = "batch", help_heading = "BATCH")]
    pub profile: Option<PathBuf>,

    /// Print JSON instead of Markdown.
    #[arg(long, help_heading = "OUTPUT")]
    pub json: bool,

    /// Write the Markdown comparison to this path instead of stdout; conflicts with --json.
    #[arg(
        short,
        long,
        value_name = "PATH",
        conflicts_with = "json",
        help_heading = "OUTPUT"
    )]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SeverityLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Critical,
}

impl SeverityLevel {
    /// The value spelling used on the command line and in JSON requests.
    pub fn label(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Critical => "critical",
        }
    }

    pub fn severity(self) -> Severity {
        match self {
            Self::Trace => Severity::Trace,
            Self::Debug => Severity::Debug,
            Self::Info => Severity::Info,
            Self::Warn => Severity::Warn,
            Self::Error => Severity::Error,
            Self::Critical => Severity::Critical,
        }
    }
}
