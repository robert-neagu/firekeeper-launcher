//! Questions asked on the terminal.
//!
//! Every answer is one line from stdin. Anything that is not a clear "yes"
//! (or a number in range) cancels, so a stray line, such as the next of
//! several pasted commands, never confirms anything.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};

static DISABLED: AtomicBool = AtomicBool::new(false);

/// Never ask, even with a terminal (the desktop app, whose stdin may still
/// be the terminal it was started from).
pub fn disable() {
    DISABLED.store(true, Ordering::Relaxed);
}

/// Whether questions can be asked: stdin is a terminal and asking is not
/// disabled.
pub fn interactive() -> bool {
    !DISABLED.load(Ordering::Relaxed) && std::io::stdin().is_terminal()
}

/// Asks a yes/no question; anything but y/yes is no.
pub fn confirm(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    Ok(is_yes(&read_line()?))
}

/// Asks for a number from 1 to `max`; anything else cancels.
pub fn ask_number(max: usize, hint: &str) -> Result<usize> {
    print!("Pick 1 to {max}, or Enter to cancel: ");
    std::io::stdout().flush()?;
    match read_line()?.trim().parse::<usize>() {
        Ok(n) if (1..=max).contains(&n) => Ok(n),
        _ => bail!("cancelled; nothing was changed ({hint})"),
    }
}

fn read_line() -> Result<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line)
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
    use super::is_yes;

    #[test]
    fn only_a_clear_yes_confirms() {
        assert!(is_yes("y\n"));
        assert!(is_yes(" YES "));
        for no in ["", "\n", "n", "yep", "fk saves preview \"Sky Recomp\"", "1"] {
            assert!(!is_yes(no), "{no:?}");
        }
    }
}
