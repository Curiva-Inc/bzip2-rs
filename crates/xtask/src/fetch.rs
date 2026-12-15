//! `fetch-oracle`: the pinned original C bzip2 into the git-ignored `oracle/bzip2` (read-only afterwards).

use crate::util::*;
use std::fs;
use std::process::Command;

/// bzip2 1.0.8 (tag `bzip2-1.0.8`) from sourceware.org.
pub fn oracle(args: &[String]) -> Result<()> {
    if !args.is_empty() {
        return Err(format!("fetch-oracle: takes no arguments (got {args:?})"));
    }
    const TAG: &str = "bzip2-1.0.8";
    const PIN: &str = "6a8690fc8d26c815e798c588f796eabe9d684cf0";
    let here = root();
    let dest = here.join("oracle/bzip2");
    if !dest.join(".git").is_dir() {
        fs::create_dir_all(here.join("oracle")).map_err(|e| format!("mkdir oracle: {e}"))?;
        let clone = |url: &str| succeeds(Command::new("git").args(["clone", "-q", url]).arg(&dest));
        if !clone("https://sourceware.org/git/bzip2.git")
            && !clone("https://github.com/libarchive/bzip2.git")
        {
            return Err(
                "cannot clone bzip2 from sourceware.org or github.com/libarchive/bzip2".into(),
            );
        }
    }
    run(git(&dest).args(["checkout", "-q", TAG]))?;
    let head = rev_parse(&dest)?;
    if head != PIN {
        return Err(format!("oracle/bzip2 at {head}, expected {PIN} ({TAG})"));
    }
    println!("oracle at {head} ({TAG})");
    Ok(())
}
