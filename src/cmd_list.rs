use crate::paths::Paths;
use crate::state::State;
use anyhow::Result;

/// List blocked domains from world-readable `state.json` (no root required — SEC-8).
pub fn run_list(paths: &Paths) -> Result<()> {
    let Some(state) = State::load(paths)? else {
        println!("Gauntlet is not initialized yet.");
        println!("Run `sudo gauntlet init` to get started.");
        return Ok(());
    };

    if state.domains.is_empty() {
        println!("No domains blocked yet.");
        println!("Add one with `sudo gauntlet add reddit.com`.");
        return Ok(());
    }

    println!("Blocked domains ({}):", state.domains.len());
    for dom in &state.domains {
        println!("  {dom}");
    }
    Ok(())
}
