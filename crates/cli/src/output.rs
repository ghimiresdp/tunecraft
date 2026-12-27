//! Text output shared by several commands: plans as coloured diffs, and
//! values that may be missing.

use anstyle::{AnsiColor, Style};
use anyhow::Result;
use tunecraft_core::{
    ctx::Ctx,
    model::{Op, Value},
    planner,
};

/// Print each op as `planner::describe` words it, indented, with its diff
/// lines coloured: removed red, added green, hunk headers cyan.
pub fn print_ops(ctx: &Ctx, ops: &[Op]) -> Result<()> {
    for op in ops {
        for line in planner::describe(ctx, op)?.lines() {
            let style = diff_style(line);
            anstream::println!("  {style}{line}{style:#}");
        }
    }
    Ok(())
}

fn diff_style(line: &str) -> Style {
    // `describe` always names the two sides `a/...` and `b/...`, which tells
    // a file header apart from a removed line that starts with `--`.
    if line.starts_with("--- a/") || line.starts_with("+++ b/") {
        Style::new().bold()
    } else if line.starts_with("@@") {
        AnsiColor::Cyan.on_default()
    } else if line.starts_with('-') {
        AnsiColor::Red.on_default()
    } else if line.starts_with('+') {
        AnsiColor::Green.on_default()
    } else {
        Style::new()
    }
}

/// A value, or `-` when there is none.
pub fn show(value: &Option<Value>) -> String {
    value.as_ref().map_or_else(|| "-".into(), Value::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_style_colours_only_diff_lines() {
        let red = AnsiColor::Red.on_default();
        let green = AnsiColor::Green.on_default();
        assert_eq!(
            diff_style("--- a/etc/sysctl.d/99-tunecraft.conf"),
            Style::new().bold()
        );
        assert_eq!(
            diff_style("+++ b/etc/sysctl.d/99-tunecraft.conf"),
            Style::new().bold()
        );
        assert_eq!(diff_style("@@ -1,3 +1,3 @@"), AnsiColor::Cyan.on_default());
        assert_eq!(diff_style("-vm.swappiness = 60"), red);
        assert_eq!(diff_style("+vm.swappiness = 180"), green);
        // A removed line that itself starts with `--` is still a removal.
        assert_eq!(diff_style("--- not a header"), red);
        assert_eq!(diff_style(" vm.page-cluster = 0"), Style::new());
        assert_eq!(
            diff_style("set /proc/sys/vm/swappiness 60 -> 180 (now)"),
            Style::new()
        );
    }
}
