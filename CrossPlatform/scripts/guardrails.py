#!/usr/bin/env python3
"""Check first-party Rust source and, in commit-msg mode, a commit message."""

import argparse
import ast
from pathlib import Path
import re
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = "CrossPlatform/scripts/guardrails.py"
LINE_LIMIT = 450

# These are existing line counts. A reduction must lower or remove the entry.
LEGACY_LINES = {
    "src/audio.rs": 842,
    "src/audio/windows_capture.rs": 553,
    "src/formatting.rs": 651,
    "src/history/tests.rs": 756,
    "src/linux.rs": 4241,
    "src/linux/clipboard_owner.rs": 1280,
    "src/linux/control.rs": 489,
    "src/linux/history_view.rs": 608,
    "src/linux/meeting_control.rs": 500,
    "src/linux/meeting_control/tests.rs": 560,
    "src/linux/output.rs": 987,
    "src/linux/recording_overlay.rs": 1732,
    "src/linux/recording_overlay/paint.rs": 494,
    "src/linux/recording_overlay/position.rs": 706,
    "src/linux/settings_view.rs": 1032,
    "src/linux/sketch.rs": 1928,
    "src/linux/sketch/keys.rs": 1038,
    "src/linux/sketch/niri_pick.rs": 554,
    "src/linux/sketch/pin_reader.rs": 1074,
    "src/linux/updates.rs": 1116,
    "src/linux/window.rs": 1129,
    "src/linux/x11_surface.rs": 451,
    "src/media_transcription.rs": 553,
    "src/meeting/bundle/tests.rs": 701,
    "src/meeting/capture/tests.rs": 780,
    "src/meeting/controller.rs": 526,
    "src/meeting/machine.rs": 791,
    "src/meeting/mod.rs": 944,
    "src/meeting/transcript.rs": 485,
    "src/meeting/transcript/tests.rs": 604,
    "src/model.rs": 672,
    "src/model/tests.rs": 959,
    "src/runtime.rs": 1585,
    "src/settings.rs": 1082,
    "src/transcription.rs": 1026,
    "src/transcription/background.rs": 538,
    "src/transcription/cohere.rs": 1182,
    "src/windows.rs": 3461,
    "src/windows/clipboard.rs": 786,
    "src/windows/desktop.rs": 1722,
    "src/windows/drawing.rs": 787,
    "src/windows/media_view.rs": 474,
    "src/windows/pill.rs": 474,
    "src/windows/pin_reader.rs": 452,
    "src/windows/words.rs": 484,
}

# Existing production calls, counted with the same rules as new calls.
LEGACY_UNWRAPS = {
    "build.rs": 20,
    "examples/ask_panel_probe.rs": 1,
    "examples/fallback_clipboard_probe.rs": 12,
    "examples/paste_focus_probe.rs": 7,
    "examples/sketch_clipboard_probe.rs": 5,
    "src/linux.rs": 1,
    "src/linux/ask_renderer.rs": 4,
    "src/linux/clipboard_owner.rs": 1,
    "src/linux/recording_overlay/position.rs": 1,
    "src/meeting/live_sketch.rs": 6,
    "src/windows/pin_reader.rs": 1,
}

ATTRIBUTION = re.compile(
    r"\bco-authored-by\s*:|\bgenerated\s+with\s+\[?"
    r"(?:(?:anthropic|openai)\s+)?(?:claude|codex)\b",
    re.IGNORECASE,
)
NON_CODE = re.compile(
    r'''//[^\n]*|/\*|(?<!\w)(?:b|c)?r(?P<hashes>\#{0,255})".*?"(?P=hashes)
    |"(?:[^"\\]|\\.)*"|'(?:[^'\\\n]|\\(?:u\{[a-fA-F0-9_]+\}|x[0-9a-fA-F]{2}|.))' ''',
    re.VERBOSE | re.DOTALL,
)
COMMENT_EDGE = re.compile(r"/\*|\*/")
TEST_ITEM = re.compile(
    r"#\[\s*(?:cfg\s*\(\s*(?:test\s*\)|all\s*\(\s*test\s*,[^\]]*\))"
    r"|(?:\w+::)*test)\s*\](?:\s*#\[[^\]]*\])*\s*"
    r"(?:(?:pub(?:\([^)]*\))?|async|const|unsafe)\s+)*(?:fn|mod|impl)\b"
)
ITEM_EDGE = re.compile(r"[{}();\[\]]")
UNWRAP = re.compile(r"\.\s*unwrap\s*\(\s*\)")


def blank(text):
    return re.sub(r"[^\n]", " ", text)


def mask_non_code(source):
    chunks = []
    cursor = 0
    while match := NON_CODE.search(source, cursor):
        chunks.append(source[cursor:match.start()])
        cursor = match.end()
        if match[0] == "/*":
            depth = 1
            for edge in COMMENT_EDGE.finditer(source, cursor):
                depth += 1 if edge[0] == "/*" else -1
                if depth == 0:
                    cursor = edge.end()
                    break
            else:
                cursor = len(source)
        chunks.append(blank(source[match.start():cursor]))
    chunks.append(source[cursor:])
    return "".join(chunks)


def item_end(source, start):
    depth = 0
    body = False
    for edge in ITEM_EDGE.finditer(source, start):
        mark = edge[0]
        if mark in "({[":
            body |= depth == 0 and mark == "{"
            depth += 1
        elif mark in ")}]":
            depth -= 1
            if depth == 0 and body:
                return edge.end()
        elif depth == 0:
            return edge.end()
    return len(source)


def production_unwraps(path, source):
    if "tests" in path.parts or path.stem == "tests" or path.stem.endswith("_tests"):
        return []
    code = mask_non_code(source)
    chunks = []
    cursor = 0
    while item := TEST_ITEM.search(code, cursor):
        chunks.append(code[cursor:item.start()])
        cursor = item_end(code, item.end())
        chunks.append(blank(code[item.start():cursor]))
    chunks.append(code[cursor:])
    return [source.count("\n", 0, match.start()) + 1 for match in UNWRAP.finditer("".join(chunks))]


def rust_files(root):
    candidates = [root / "build.rs"]
    for folder in ("src", "examples", "tests"):
        candidates.extend((root / folder).rglob("*.rs"))
    return sorted(path for path in candidates if path.is_file())


def committed_line_limits(root):
    if not (root.parent / ".git").exists():
        return None
    git = ["git", "-C", str(root.parent)]
    tracked = subprocess.check_output([*git, "ls-tree", "HEAD", "--", SCRIPT])
    if not tracked:
        return None
    old_script = subprocess.check_output([*git, "show", f"HEAD:{SCRIPT}"])
    for statement in ast.parse(old_script).body:
        if isinstance(statement, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id == "LEGACY_LINES"
            for target in statement.targets
        ):
            return ast.literal_eval(statement.value)
    raise ValueError(f"{SCRIPT} in HEAD has no LEGACY_LINES baseline")


def check_source(root):
    problems = []
    previous_limits = committed_line_limits(root)
    for path, limit in sorted(LEGACY_LINES.items()):
        if previous_limits is not None and limit > previous_limits.get(path, LINE_LIMIT):
            problems.append(f"{path}: legacy line allowance may only shrink")

    files = rust_files(root)
    seen = set()
    for file in files:
        path = file.relative_to(root)
        key = path.as_posix()
        seen.add(key)
        source = file.read_text(encoding="utf-8")
        size = source.count("\n") + bool(source and not source.endswith("\n"))
        limit = LEGACY_LINES.get(key, LINE_LIMIT)
        if size > limit:
            problems.append(f"{key}: {size} lines exceeds the {limit}-line limit")
        elif key in LEGACY_LINES and size < limit:
            action = f"lower its legacy line allowance to {size}" if size > LINE_LIMIT else "remove its legacy line allowance"
            problems.append(f"{key}: {size} lines, {action}")

        lines = production_unwraps(path, source)
        allowance = LEGACY_UNWRAPS.get(key, 0)
        if len(lines) > allowance:
            locations = ", ".join(map(str, lines))
            problems.append(
                f"{key}: {len(lines)} production .unwrap() calls exceeds the allowance "
                f"of {allowance} (lines {locations})"
            )
    for path in sorted(LEGACY_LINES.keys() - seen):
        problems.append(f"{path}: remove the legacy line allowance for this deleted file")
    if problems:
        print("\n".join(problems), file=sys.stderr)
        return 1
    print(f"Guardrails passed ({len(files)} Rust files).", flush=True)
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-commit-msg", type=Path, metavar="FILE")
    parser.add_argument("--fmt", action="store_true", help="also run cargo fmt --check")
    parser.add_argument("--clippy", action="store_true", help="also lint the engine library")
    args = parser.parse_args()
    if args.check_commit_msg is not None:
        if args.fmt or args.clippy:
            parser.error("--check-commit-msg is a separate hook mode")
        if ATTRIBUTION.search(args.check_commit_msg.read_text(encoding="utf-8")):
            print(f"{args.check_commit_msg}: remove the AI attribution", file=sys.stderr)
            return 1
        return 0

    if status := check_source(ROOT):
        return status
    for requested, command in (
        (args.fmt, ["cargo", "fmt", "--check"]),
        (args.clippy, ["cargo", "clippy", "--locked", "--lib", "--", "-D", "warnings"]),
    ):
        if requested and (status := subprocess.run(command, cwd=ROOT).returncode):
            return status
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Guardrails could not run: {error}")
