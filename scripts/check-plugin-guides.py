"""Check that the staged bilingual plugin guides can be reached and downloaded."""
from html.parser import HTMLParser
from pathlib import Path
import sys
from urllib.parse import urlsplit


class Links(HTMLParser):
    def __init__(self):
        super().__init__()
        self.local = []
        self.form = None
        self.in_form = False

    def handle_starttag(self, tag, attrs):
        attributes = dict(attrs)
        for key in ("href", "src"):
            target = urlsplit(attributes.get(key, ""))
            if not target.scheme and not target.netloc and target.path:
                self.local.append(target.path)
        if attributes.get("id") == "settings-form-code":
            self.form, self.in_form = "", True

    def handle_endtag(self, tag):
        self.in_form = self.in_form and tag != "pre"

    def handle_data(self, data):
        if self.in_form:
            self.form += data


def links_from(page):
    parser = Links()
    parser.feed(page.read_text(encoding="utf-8"))
    return [(page.parent / link).resolve() for link in parser.local]


def form_from(page):
    parser = Links()
    parser.feed(page.read_text(encoding="utf-8"))
    return parser.form.strip().splitlines()


def documented_form():
    """The example that `cargo test` compiles and runs in the documentation of the SDK."""
    source = Path(__file__).parents[1] / "crates/plugin-sdk/src/fields.rs"
    lines = source.read_text(encoding="utf-8").splitlines()
    start = lines.index("//! ```") + 1
    return [line.removeprefix("//!").removeprefix(" ") for line in lines[start:lines.index("//! ```", start)]]


def main(root):
    english = root / "plugins/index.html"
    polish = root / "pl/plugins/index.html"
    for home, guide, alternate in ((root, english, polish), (root / "pl", polish, english)):
        assert guide.parent in links_from(home / "index.html"), home
        targets = links_from(guide)
        assert alternate.parent in targets, guide
        market = guide.parent / "marketplace.html"
        assert market in targets, guide
        market_targets = links_from(market)
        assert alternate.parent / "marketplace.html" in market_targets, market
        targets += market_targets
        assert form_from(guide) == documented_form(), f"{guide}: the settings form differs"
        for download in (
            "Cargo.toml.txt", "main.rs.txt", "counter.rs.txt", "settings.rs.txt", "showcase.rs.txt"
        ):
            assert root / "plugins" / download in targets, guide
        for target in targets:
            assert target.is_relative_to(root), target
            page = target / "index.html" if target.is_dir() else target
            assert page.is_file(), f"{guide}: {target} does not exist"


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
