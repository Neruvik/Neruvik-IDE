//! What a breakpoint does, in words.

use neruvik_debugger::{Breakpoint, Hits};

/// When it stops and what it prints, in a line. Empty for a plain one.
pub fn summary(breakpoint: &Breakpoint) -> String {
    let mut parts = Vec::new();
    if !breakpoint.condition.is_empty() {
        parts.push(t!("debug_panel.when", condition = breakpoint.condition).into_owned());
    }
    parts.extend(breakpoint.hits.map(|hits| {
        let n = hits.count();
        let text = match hits {
            Hits::From(_) => t!("debug_panel.hits.from", n = n),
            Hits::Exactly(_) => t!("debug_panel.hits.exactly", n = n),
            Hits::Every(_) => t!("debug_panel.hits.every", n = n),
        };
        text.into_owned()
    }));
    if !breakpoint.log.is_empty() {
        parts.push(t!("debug_panel.prints", text = breakpoint.log).into_owned());
    }
    parts.join(" \u{b7} ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use neruvik_debugger::Look;

    #[test]
    fn a_breakpoint_tells_what_it_does() {
        let mut breakpoint = Breakpoint::default();
        assert_eq!(
            (breakpoint.look(), &*summary(&breakpoint)),
            (Look::Plain, "")
        );
        breakpoint.condition = "$item > 60".into();
        breakpoint.hits = Some(Hits::Every(2));
        assert_eq!(breakpoint.look(), Look::Conditional);
        assert_eq!(summary(&breakpoint), "when $item > 60 \u{b7} every 2 hits");
        breakpoint.log = "x".into();
        assert_eq!(breakpoint.look(), Look::Prints);
        breakpoint.off = true;
        assert_eq!(breakpoint.look(), Look::Off);
    }
}
