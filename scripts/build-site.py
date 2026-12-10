#!/usr/bin/env python3
"""Build the Top Control website (GitHub Pages) from README.md.

The README is rendered by GitHub's Markdown API in GFM mode, so the page
matches what github.com shows. The HTML is then post-processed: headings get
the same ids GitHub gives them (so the README's own #anchors work), the
table wrapper elements GitHub's API adds are removed, and relative links to
repository files are pointed at the file on github.com. Images under
docs/images/ and the app icon are copied next to the page. The privacy
policy (site/privacy.html) and the stylesheet are copied as they are.

The output directory is wiped and rebuilt on every run.

Disclaimer: provided as-is, without warranty of any kind.

Last modified: 2026-12-10 [2026-12-10]
Written for: Python 3.12+, Linux/macOS/Windows. Runs in GitHub Actions on
ubuntu-latest (.github/workflows/pages.yml).

Naming conventions: snake_case for functions/variables, PascalCase for
classes, UPPER_CASE for constants.

Non-standard-library imports: none. Needs network access to api.github.com.
Set GITHUB_TOKEN to avoid the unauthenticated rate limit (60 per hour).
"""

import argparse
import html
import json
import logging
import os
import posixpath
import re
import shutil
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Final

logger = logging.getLogger(__name__)

# Repository root (this file lives in <root>/scripts/).
REPO_ROOT: Final[Path] = Path(__file__).resolve().parent.parent

# `owner/name` on GitHub, used for the API's link context and blob links.
REPO: Final[str] = "maldis018/topcontrol"

# Where relative links to repository files point: the file's page for
# links, its raw bytes for images.
BLOB_BASE: Final[str] = f"https://github.com/{REPO}/blob/main/"
RAW_BASE: Final[str] = f"https://github.com/{REPO}/raw/main/"

# The only output directory inside the repository the script may wipe.
DEFAULT_OUT: Final[Path] = REPO_ROOT / "_site"

# GitHub's Markdown rendering endpoint.
MARKDOWN_API: Final[str] = "https://api.github.com/markdown"

# Network timeout for the API call.
API_TIMEOUT_SECONDS: Final[float] = 30.0

# Placeholder in site/index.template.html replaced by the rendered README.
CONTENT_MARKER: Final[str] = "<!-- README -->"

# Files copied into the output unchanged, as pairs of (source relative to
# the repo root, path inside the output dir). Keep in sync with the
# inputs listed in the header of .github/workflows/pages.yml.
STATIC_FILES: Final[tuple[tuple[str, str], ...]] = (
    ("site/privacy.html", "privacy.html"),
    ("site/style.css", "style.css"),
    ("assets/icon.svg", "icon.svg"),
)

# Directory (relative to the repo root) whose files are served as-is and
# which README links may therefore keep pointing at relatively.
SERVED_DIR: Final[str] = "docs/images"

# Exit codes.
EXIT_OK: Final[int] = 0
EXIT_API_ERROR: Final[int] = 1
EXIT_BAD_INPUT: Final[int] = 2

# An opening heading tag as GitHub's API emits it, plus its content.
HEADING_RE: Final[re.Pattern[str]] = re.compile(
    r"<h([1-6])( dir=\"auto\")?>(.*?)</h\1>", re.DOTALL
)

# A relative href or src attribute value (no scheme, not an anchor).
LINK_ATTR_RE: Final[re.Pattern[str]] = re.compile(
    r"(href|src)=\"(?![a-z][a-z0-9+.-]*:|#|/)([^\"]+)\""
)

# Any HTML tag, for stripping heading text down to plain words.
TAG_RE: Final[re.Pattern[str]] = re.compile(r"<[^>]+>")


class BuildError(Exception):
    """Raised when the site can't be built from the given inputs."""


def render_markdown(markdown: str, token: str | None) -> str:
    """Render Markdown to HTML with GitHub's Markdown API.

    Args:
        markdown: The Markdown source.
        token: A GitHub token, or None for an unauthenticated request.

    Returns:
        The rendered HTML fragment.

    Raises:
        BuildError: The API call failed.
    """
    body = json.dumps({"text": markdown, "mode": "gfm", "context": REPO})
    request = urllib.request.Request(
        MARKDOWN_API,
        data=body.encode(),
        method="POST",
        headers={
            "Accept": "application/vnd.github+json",
            "Content-Type": "application/json",
            "User-Agent": "topcontrol-site-build",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    if token:
        request.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(request, timeout=API_TIMEOUT_SECONDS) as resp:
            return resp.read().decode("utf-8")
    except (urllib.error.URLError, TimeoutError) as err:
        raise BuildError(f"GitHub Markdown API request failed: {err}") from err


def slugify(heading_html: str) -> str:
    """Turn a heading's HTML into the anchor id GitHub would give it.

    GitHub lowercases the text, drops everything that isn't a letter,
    digit, space, hyphen or underscore, and turns spaces into hyphens.

    Args:
        heading_html: The inner HTML of the heading.

    Returns:
        The slug, without any duplicate suffix.

    Examples:
        >>> slugify("Desktop app on macOS (preview)")
        'desktop-app-on-macos-preview'
        >>> slugify("The <code>topctl</code> CLI")
        'the-topctl-cli'
    """
    text = html.unescape(TAG_RE.sub("", heading_html)).strip().lower()
    text = re.sub(r"[^\w\- ]", "", text)
    return text.replace(" ", "-")


def add_heading_ids(fragment: str) -> str:
    """Give every heading a GitHub-style id, numbering duplicates.

    A suffix is added until the id is unique, so a heading whose own text
    ends in a number can't collide with a numbered duplicate.

    Args:
        fragment: Rendered HTML from the Markdown API.

    Returns:
        The HTML with an id on each h1 to h6.

    Examples:
        >>> add_heading_ids("<h2>Usage</h2><h2>Usage</h2><h2>Usage 1</h2>")
        '<h2 id="usage">Usage</h2><h2 id="usage-1">Usage</h2><h2 id="usage-1-1">Usage 1</h2>'
    """
    issued: set[str] = set()

    def replace(match: re.Match[str]) -> str:
        """Build one heading tag with its id."""
        level, inner = match.group(1), match.group(3)
        base = slug = slugify(inner)
        suffix = 0
        while slug in issued:
            suffix += 1
            slug = f"{base}-{suffix}"
        issued.add(slug)
        return f'<h{level} id="{slug}">{inner}</h{level}>'

    return HEADING_RE.sub(replace, fragment)


def rewrite_links(fragment: str) -> str:
    """Point relative links at github.com unless the file is served here.

    Paths are normalized first (so ./docs/images/x.png counts as served).
    Files under SERVED_DIR are copied into the site, so links to them stay
    relative. Other links (CHANGELOG.md, docs/*.md, source files) point at
    the file's page on the main branch, and other images at its raw bytes.

    Args:
        fragment: Rendered HTML.

    Returns:
        The HTML with relative links rewritten.

    Examples:
        >>> rewrite_links('<img src="./docs/images/a.png">')
        '<img src="docs/images/a.png">'
        >>> rewrite_links('<a href="CHANGELOG.md">c</a>')  # doctest: +ELLIPSIS
        '<a href="https://github.com/.../blob/main/CHANGELOG.md">c</a>'
        >>> rewrite_links('<img src="assets/icon.svg">')  # doctest: +ELLIPSIS
        '<img src="https://github.com/.../raw/main/assets/icon.svg">'
        >>> rewrite_links('<a href="#install">i</a> <a href="https://x.org">x</a>')
        '<a href="#install">i</a> <a href="https://x.org">x</a>'
    """

    def replace(match: re.Match[str]) -> str:
        """Rewrite one attribute value."""
        attr, target = match.group(1), posixpath.normpath(match.group(2))
        if target.startswith(f"{SERVED_DIR}/"):
            return f'{attr}="{target}"'
        base = RAW_BASE if attr == "src" else BLOB_BASE
        return f'{attr}="{base}{target}"'

    return LINK_ATTR_RE.sub(replace, fragment)


def clean_fragment(fragment: str) -> str:
    """Apply every post-processing step to the API's HTML.

    Args:
        fragment: Rendered HTML from the Markdown API.

    Returns:
        HTML ready to drop into the page template.
    """
    # GitHub wraps tables in a custom element its own JS styles; it has no
    # meaning in a plain page. (The misspelling is GitHub's.)
    fragment = re.sub(r"</?markdown-accessiblity-table>", "", fragment)
    fragment = add_heading_ids(fragment)
    return rewrite_links(fragment)


def copy_static_files(out_dir: Path) -> None:
    """Copy the privacy page, stylesheet, icon and README images.

    Args:
        out_dir: The output directory (already created).

    Raises:
        BuildError: A source file is missing.
    """
    for source, dest in STATIC_FILES:
        source_path = REPO_ROOT / source
        if not source_path.is_file():
            raise BuildError(f"missing {source}")
        shutil.copy2(source_path, out_dir / dest)
    images = REPO_ROOT / SERVED_DIR
    if images.is_dir():
        shutil.copytree(images, out_dir / SERVED_DIR)


def build_site(out_dir: Path, token: str | None) -> None:
    """Build the whole site into out_dir, replacing whatever was there.

    Args:
        out_dir: The output directory.
        token: A GitHub token, or None.

    Raises:
        BuildError: An input is missing or the API call failed.
    """
    template_path = REPO_ROOT / "site" / "index.template.html"
    readme_path = REPO_ROOT / "README.md"
    template = template_path.read_text(encoding="utf-8")
    if template.count(CONTENT_MARKER) != 1:
        raise BuildError(f"{template_path} must contain {CONTENT_MARKER} once")
    fragment = render_markdown(readme_path.read_text(encoding="utf-8"), token)
    page = template.replace(CONTENT_MARKER, clean_fragment(fragment))

    # Start from an empty directory so removed files don't linger.
    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True)
    (out_dir / "index.html").write_text(page, encoding="utf-8")
    copy_static_files(out_dir)
    logger.info("built %s", out_dir)


def build_parser() -> argparse.ArgumentParser:
    """Build the command-line parser.

    Returns:
        The configured ArgumentParser.
    """
    parser = argparse.ArgumentParser(
        description=(
            "Build the Top Control GitHub Pages site: index.html from "
            "README.md (rendered by GitHub's Markdown API) plus the "
            "privacy policy, stylesheet and images."
        ),
        epilog="Set GITHUB_TOKEN to authenticate the Markdown API call.",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=DEFAULT_OUT,
        help=(
            "output directory, wiped first; must be outside the repository "
            "or <repo>/_site (default: <repo>/_site)"
        ),
    )
    parser.add_argument(
        "-v", "--verbose", action="store_true", help="log debug output"
    )
    return parser


def main() -> None:
    """Entry point: parse arguments, build the site, set the exit code."""
    args = build_parser().parse_args()
    logging.basicConfig(
        level=logging.DEBUG if args.verbose else logging.INFO,
        format="%(levelname)s: %(message)s",
    )
    out_dir: Path = args.out.resolve()
    # The output dir is wiped, so refuse anything that holds the repository
    # or sits inside it, except the default (ignored) _site.
    overlaps_repo = out_dir.is_relative_to(REPO_ROOT) or REPO_ROOT.is_relative_to(
        out_dir
    )
    if overlaps_repo and out_dir != DEFAULT_OUT:
        logger.error("refusing to use %s as the output directory", out_dir)
        sys.exit(EXIT_BAD_INPUT)
    try:
        build_site(out_dir, os.environ.get("GITHUB_TOKEN") or None)
    except BuildError as err:
        logger.error("%s", err)
        sys.exit(EXIT_API_ERROR)
    sys.exit(EXIT_OK)


if __name__ == "__main__":
    main()
