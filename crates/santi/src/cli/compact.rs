use clap::Subcommand;

fn slot(value: &str) -> Result<String, String> {
    let mut value = value.trim();
    if let Some(rest) = value.strip_prefix('[') {
        value = rest.trim();
    }
    if let Some(rest) = value.strip_suffix(']') {
        value = rest.trim();
    }
    if value.is_empty() {
        return Err("a slot id must not be empty".into());
    }
    Ok(value.to_string())
}

#[derive(Subcommand)]
pub enum Compact {
    #[command(
        about = "POST /api/v1/strands/{id}/compact — collapse a range into a summary. With no range, collapses everything settled since the last occupied slot and keeps the most recent message live. Strand from --strand/SANTI_STRAND_ID; soul from --soul/SANTI_SOUL_ID"
    )]
    Exec {
        #[arg(
            help = "First boundary id: fixed projected message or completed exchange reasoning anchor. Omit both --first and --last to collapse everything settled since the last occupied slot, keeping the most recent message live",
            long = "first",
            id = "first",
            value_name = "FIRST",
            requires = "last"
        )]
        head: Option<String>,
        #[arg(
            help = "Last boundary id: fixed projected message or completed exchange final result",
            long,
            requires = "first"
        )]
        last: Option<String>,
        #[arg(help = "The summary text. Mutually exclusive with --summary-file")]
        #[arg(long, conflicts_with = "file", required_unless_present = "file")]
        summary: Option<String>,
        #[arg(
            help = "Read the summary from a file (or `-` for stdin) instead of --summary",
            long = "summary-file",
            value_name = "SUMMARY_FILE"
        )]
        file: Option<String>,
        #[arg(
            help = "Compact ids of occupied slots to absorb into this one. Repeat the flag, or pass one comma-separated list; spaces and a wrapping pair of brackets are ignored. Two or more merge them, one rewrites its summary in place. The set must be contiguous",
            long,
            value_delimiter = ',',
            value_parser = slot,
            conflicts_with_all = ["first", "last"]
        )]
        absorb: Vec<String>,
    },
    #[command(about = "Create a provider-visible compact capsule with provenance/risk metadata")]
    Capsule {
        #[arg(
            help = "First boundary id: fixed projected message or completed exchange reasoning anchor",
            long = "first",
            id = "first",
            value_name = "FIRST",
            conflicts_with = "from"
        )]
        head: Option<String>,
        #[arg(
            help = "Last boundary id: fixed projected message or completed exchange final result",
            long,
            conflicts_with = "to"
        )]
        last: Option<String>,
        #[arg(
            help = "First message seq of the range",
            long,
            conflicts_with = "first"
        )]
        from: Option<i64>,
        #[arg(help = "Last message seq of the range", long, conflicts_with = "last")]
        to: Option<i64>,
        #[arg(help = "The summary text. Mutually exclusive with --summary-file")]
        #[arg(long, conflicts_with = "file", required_unless_present = "file")]
        summary: Option<String>,
        #[arg(
            help = "Read the summary from a file (or `-` for stdin) instead of --summary",
            long = "summary-file",
            value_name = "SUMMARY_FILE"
        )]
        file: Option<String>,
        #[arg(
            help = "Who/what authored this capsule decision",
            long,
            default_value = "operator"
        )]
        source: String,
        #[arg(help = "Why this range is being compressed", long)]
        reason: String,
        #[arg(help = "Known risk or lossiness in the summary", long)]
        risk: String,
        #[arg(help = "How to inspect the original covered range")]
        #[arg(
            long,
            default_value = "original entries remain queryable with compact query"
        )]
        queryability: String,
        #[arg(
            help = "Validate and preview the capsule plan without writing a compact",
            long
        )]
        dry: bool,
    },
    #[command(about = "GET /api/v1/compacts/{id} — expand a compact's covered range (paginated)")]
    Query {
        #[arg(long)]
        compact: String,
        #[arg(long)]
        keyword: Option<String>,
        #[arg(long = "page-index", value_name = "PAGE_INDEX", default_value_t = 0)]
        index: i64,
        #[arg(long = "page-size", value_name = "PAGE_SIZE", default_value_t = 50)]
        size: i64,
    },
}
