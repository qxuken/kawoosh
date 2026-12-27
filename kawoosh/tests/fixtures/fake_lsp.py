#!/usr/bin/env python3
"""A language server that speaks just enough JSON-RPC to test the pool:
initialize; a diagnostic on didOpen (the first word of line 0, message
"boom" — and on didChange only when the text has `!!` in it: an error on
every line, the cascade a half-typed line gets, so a test can watch it
wait for the typing to pause); completion
(hello_world, help — or, after a `.` in the text it was last sent,
member_a and member_b, so a test can see the request was made on the
synced text: member_a as TypeScript sends it, an edit over the `.` or
`?.` before it putting that again, and after a bare `.` member_c too,
putting `?.member_c` over the `.`); hover ("the hover"); definition (line 1, character 0 of
the same file); progress: on `initialized` a work-done token
"Loading workspace" begins (after asking to create it) and reports
3/12 at 50%, and the first didChange ends it — and sends a
window/showMessage warning ("the warning") and a window/logMessage
("the log line"), so a test can see where each lands; a line on stderr
at start ("fake server starting"), which is the log's too. Round two
(roadmap step 7): `initialize` declares `.` as the completion trigger
and the rename, references, code action, formatting and type
definition providers; rename answers a WorkspaceEdit renaming the word
at the position and adding a `// renamed` line at the top; references
lists two places (0:0 and 1:4); a code action request offers "Add
semicolon" (an edit: `;` at the end of the line) and "Run the command"
(a bare command `fake.apply`, whose execution sends a
`workspace/applyEdit` putting `// applied` at the top), and first,
when a line above it has `await ` in it, "Remove unnecessary 'await'"
— TypeScript's shape: one edit rewriting the text from the `await` to
the end of the line after, the `await ` left out; formatting is
one edit replacing the text with `// formatted` above it; the type
definition is line 0 of the same file. Round three (roadmap step 20):
implementation answers two LocationLinks (lines 0 and 1), declaration
one Location (0:3); documentSymbol a hierarchical `main` (a function,
0:3) holding `inner` (a variable, 1:4); workspace/symbol the symbols
`Widget` (a struct) and `widget_fn` whose names contain the query,
case aside, both in the file last opened, at 1:0 and 0:3; inlayHint a
string label `: i32` at 0:7 and a parts label `x` `y` at 1:0; the
hover's second paragraph names `Widget`. Lists (docs/design/lists.md): a
document opened with `@long` in it gets a second, TypeScript-shaped
error on that line — two lines of message, source `ts`, code 2322 — and
one with `@workspace` in it a warning published for `other.rs` beside
it, a file never sent (1:4–1:7, `rustc` `E0425`). A document with
`@minified` in it formats as a formatter answers a minified bundle: a
space after every `;`, an edit each, in UTF-16 columns. Started with
`--refuse`, it answers `initialize` with an error, as
typescript-language-server does with no TypeScript to run, and exits;
with `--no-format`, it does not declare formatting. A text changed to
have `@crash` in it, or opened with `@crash-open`, makes it say "fake
server crashing" on stderr and exit with 3. Started with `--ask
METHOD`, a document's first open sends the request METHOD of its own
(id 4000), and the result it is answered with is published as that
document's one diagnostic, `answered: RESULT` in JSON. Watched files
(lsp-rules.md Decision 7): `--watch ID KIND GLOB`, any number of them —
or `--watch-rel ID KIND GLOB`, the glob a RelativePattern under the
root — registers on `initialized` one `workspace/didChangeWatchedFiles`
registration per ID with its watchers (KIND 0 names none), and notes
"registered" once answered; each `workspace/didChangeWatchedFiles` it
gets is noted, a change at a time, as "watched: created NAME" (changed,
deleted; NAME the file's); a text changed to have `@unwatch ID` in it
unregisters ID, noted "unregistered ID" once answered. The notes so far
are published on the first document it was sent, as information beside
its "boom". Runnables (compile.md Decision 18): it declares
`experimental.runnables`, and `experimental/runnables` answers a cargo
test named for the position's line (`tests::at_line_N`), `cargo check
-p fake` (its label the command), a `shell` runnable `make 'it all'`,
and one of a kind nobody runs — each in the root. The
`initializationOptions` it was started with, if any, are a note:
`init: JSON`, keys sorted (lsp-servers.md Decision 8). With
`--workspace-pull` it declares workspace diagnostics, and each
`workspace/diagnostic` answers a full report for `src/pulled.rs` — a
warning "pulled (N)", or "had ID (N)" when the request carried ID as
that file's previous result — with result `rN`, and an unchanged one for
`src/same.rs` (lists.md Decision 8). With `--incremental` it declares
incremental sync and applies each ranged change to the text it holds; a
text with `@echo` in it gets an information diagnostic at 0:0, "ranged
N: TEXT", N the ranged changes it has had and TEXT the text it holds as
JSON (lsp-rules.md Decision 8). With `--save` it asks to hear of saves,
with `--save-text` with the text; a `didSave` is an information
diagnostic at 0:0, "saved with TEXT" (as JSON) or "saved without its
text" (lsp-rules.md Decision 9). With `--resolve` it fills candidates
in when asked (completion.md Decision 10): `resolveProvider` declared,
its candidates — hello_world, help and MIIEvSecretKeyMaterial — sent
with no documentation and a `data` each, and `completionItem/resolve`
answers the item with detail `fn LABEL()` and documentation "docs for
LABEL", a second paragraph naming MIIEvSecretKeyMaterial; with
`--resolve-never` too it never answers a resolve, for a test that hands
the answer in itself. With `--secret-items` its candidates are two
whose labels hold a secret beside the text they put — `"MIIEvSecret…"`
(a masked word, quoted) putting `help_mii`, and `help sk_live_9f`
putting `help_live` with the detail `key sk_live_9f`. With `--snippets`
its candidates are snippets (`insertTextFormat` 2, completion.md
Decision 7) — but only when the client said `snippetSupport: true`;
told otherwise, it offers `nosnippets` alone. Each body but one starts
with its label: `zfor` (a for loop with `$0` inside), `zpair` (one
field twice), `znest` (a placeholder in a placeholder), `zvars`
(`$TM_FILENAME`), `zbroken` (an unclosed placeholder), `zasis` (three
lines, `insertTextMode` asIs), `zedit` (a `textEdit` putting
`zedit(${1:arg})`); `zchoice` puts a choice and a placeholder, its body
nothing like its label. With `--signature` it says signatures
(completion.md Decision 10): `signatureHelpProvider` with `(` and `,`
as its triggers; the call around the position is the last unmatched
`(` before it in the text it holds, the name the word before it, the
active parameter the commas at its depth since — `pair` (one
signature, its parameters by string, each documented, the signature's
documentation two paragraphs), `over` (two overloads, their parameters
by UTF-16 offsets, the first with an `é`), `secret` (whose label and
documentation name MIIEvSecretKeyMaterial), `none` (no parameters), `max`
(two overloads); any
other name, or no call, is `null`. Asked again (`isRetrigger`), the
overload in `activeSignatureHelp` is the one it answers. Its
candidates are then `pair` and `none` (functions, plain, each
documented) and, told
`snippetSupport`, `pair_snip(…)` (a function whose snippet puts
`pair_snip(${1:a}, ${2:b})$0`). With `--signature-never` too it never
answers a signature, for a test that hands the answer in itself.
Instances (lsp-rules.md Decisions 10, 12): `initialize` says on stderr
"fake server in NAME", NAME its root's last folder, so two instances
say apart; it says "fake server pid PID" as it starts, so a test can
ask whether the process is gone or left a zombie; `exit` says "fake
server exiting" and exits, as the protocol has it after `shutdown` —
but with `--exit-never` it stays, to be killed; with `--hover-never` it
never answers a hover, a request left in flight; with `--grandchild` it
starts a `sleep 20` holding its stdout and stderr, so they stay open
after it exits; with `--publish-on-shutdown` a `shutdown` is answered
after a warning "late" published for `src/late.rs` under its root."""
import json
import re, sys, time
from pathlib import Path

docs = {}
served_root = None
snippet_support = False
ended = False
last_uri = None
print("fake server starting", file=sys.stderr, flush=True)
print("fake server pid %d" % __import__("os").getpid(), file=sys.stderr, flush=True)
if "--grandchild" in sys.argv:
    import subprocess
    subprocess.Popen(["sleep", "20"])

def path_of(uri):
    from urllib.parse import unquote, urlparse
    path = unquote(urlparse(uri).path)
    # `file:///C:/x` on Windows: the drive, not a root above it.
    return path[1:] if re.match(r"^/[A-Za-z]:", path) else path

def offset_of(text, pos):
    """A protocol position (line, UTF-16 character) as an index into `text`."""
    lines = text.split("\n")
    at = sum(len(l) + 1 for l in lines[:pos["line"]])
    line = lines[pos["line"]] if pos["line"] < len(lines) else ""
    units = 0
    for i, ch in enumerate(line):
        if units >= pos["character"]:
            return at + i
        units += len(ch.encode("utf-16-le")) // 2
    return at + len(line)

def char_before(uri, pos):
    lines = docs.get(uri, "").split("\n")
    line = lines[pos["line"]] if pos["line"] < len(lines) else ""
    c = pos["character"]
    return line[c - 1] if 0 < c <= len(line) else ""

def read():
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(length))

def send(msg):
    body = json.dumps(msg).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()

# `--linter NAME`: a server beside the language's own (lsp-installs.md
# Decision 7) — a warning "NAME: lint" on line 0 of every document it
# holds, a code action "NAME fix" running command `NAME.fix`, whose
# execution puts `// NAME fixed` at the top; nothing else (no hover,
# completion, rename), and no progress or messages.
LINTER = sys.argv[sys.argv.index("--linter") + 1] if "--linter" in sys.argv else None
ASK = sys.argv[sys.argv.index("--ask") + 1] if "--ask" in sys.argv else None
asked = False
save_test = Path(sys.argv[sys.argv.index("--save-test") + 1]) if "--save-test" in sys.argv else None
formats = []
late_format = None
late_edit = None
delay_action = "--actions-after-change" in sys.argv
first_action = None

# `--watch` / `--watch-rel`: each registration's watchers, by ID.
WATCHES = {}
for i, a in enumerate(sys.argv):
    if a in ("--watch", "--watch-rel"):
        rid, kind, glob = sys.argv[i + 1:i + 4]
        WATCHES.setdefault(rid, []).append((a == "--watch-rel", int(kind), glob))
# `--signature`'s signatures, by the name of the call.
SIGS = {
    "pair": [{"label": "fn pair(a: i32, b: &str) -> bool",
              "documentation": {"kind": "markdown", "value": "Pairs two things.\n\nMore about pairing."},
              "parameters": [{"label": "a: i32", "documentation": "the first"},
                             {"label": "b: &str", "documentation": "the second\n\nand more"}]}],
    "over": [{"label": "over(é: u8)", "parameters": [{"label": [5, 10]}]},
             {"label": "over(x: u8, y: u8)", "parameters": [{"label": [5, 10]}, {"label": [12, 17]}]}],
    "secret": [{"label": "fn secret(key: MIIEvSecretKeyMaterial)",
                "documentation": "uses MIIEvSecretKeyMaterial",
                "parameters": [{"label": "key: MIIEvSecretKeyMaterial"}]}],
    "none": [{"label": "fn none()", "parameters": []}],
    "max": [{"label": "max(a: i32, b: i32)", "parameters": [{"label": "a: i32"}, {"label": "b: i32"}]},
            {"label": "max(a: f64, b: f64)", "parameters": [{"label": "a: f64"}, {"label": "b: f64"}]}],
}
root_uri = None
first_uri = None
notes = []
pulls = 0
ranged = 0
# Unregistrations asked, by request id: the registration's ID.
unwatching = {}

def boom():
    return {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}},
            "severity": 1, "message": "boom"}

def noted():
    return [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
             "severity": 3, "message": n} for n in notes]

def report():
    if first_uri:
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": first_uri, "diagnostics": [boom()] + noted()}})

def watcher(relative, kind, glob):
    w = {"globPattern": {"baseUri": root_uri, "pattern": glob} if relative else glob}
    if kind:
        w["kind"] = kind
    return w

# `--vue NAME`: a template server beside the language's own, as Vue's
# is beside TypeScript's (lsp-servers.md Decision 9): completion offers
# `NAME_tag`, a hover it declares and answers empty; a document opened
# sends `tsserver/request` [[7, "_vue:projectInfo", {"file": PATH}]],
# and the `tsserver/response` it gets back is published on it as an
# information diagnostic, "relayed: PARAMS" as JSON.
VUE = sys.argv[sys.argv.index("--vue") + 1] if "--vue" in sys.argv else None

def vue(method, mid, m):
    global last_uri
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": {
            "completionProvider": {}, "hoverProvider": True}}})
    elif method == "textDocument/didOpen":
        last_uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "method": "tsserver/request",
              "params": [[7, "_vue:projectInfo", {"file": "main.rs"}]]})
    elif method == "tsserver/response":
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": last_uri, "diagnostics": [{"range": {"start": {"line": 0, "character": 0},
                                                        "end": {"line": 0, "character": 1}},
                                              "severity": 3,
                                              "message": "relayed: " + json.dumps(m["params"], sort_keys=True)}]}})
    elif method == "textDocument/completion":
        send({"jsonrpc": "2.0", "id": mid, "result": [{"label": VUE + "_tag"}]})
    elif method == "textDocument/hover":
        send({"jsonrpc": "2.0", "id": mid, "result": None})
    elif mid is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": None})

def lint(method, mid, m):
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": {
            "codeActionProvider": True,
            "executeCommandProvider": {"commands": [LINTER + ".fix"]}}}})
    elif method in ("textDocument/didOpen", "textDocument/didChange"):
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": uri, "diagnostics": [{"range": {"start": {"line": 0, "character": 0},
                                                   "end": {"line": 0, "character": 1}},
                                         "severity": 2, "source": LINTER, "message": LINTER + ": lint"}]}})
    elif method == "textDocument/codeAction":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": mid, "result": [
            {"title": LINTER + " fix", "command": LINTER + ".fix", "arguments": [uri]}]})
    elif method == "workspace/executeCommand":
        uri = m["params"]["arguments"][0]
        send({"jsonrpc": "2.0", "id": mid, "result": None})
        send({"jsonrpc": "2.0", "id": 3000, "method": "workspace/applyEdit", "params": {
            "label": LINTER + " fix", "edit": {"changes": {uri: [
                {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
                 "newText": "// " + LINTER + " fixed\n"}]}}}})
    elif mid is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": None})

while True:
    m = read()
    if m is None:
        break
    method = m.get("method")
    mid = m.get("id")
    if method == "$/cancelRequest" and late_format is not None and m["params"]["id"] == late_format:
        # The request is already expired. Deliberately answer it anyway.
        at = {"line": 0, "character": 0}
        send({"jsonrpc": "2.0", "id": late_format, "result": [
            {"range": {"start": at, "end": at}, "newText": "STALE"}]})
        (save_test / "cancelled").touch()
        continue
    if method == "initialize":
        served_root = path_of(m["params"].get("rootUri") or "").rstrip("/")
        print("fake server in " + served_root.rsplit("/", 1)[-1], file=sys.stderr, flush=True)
    if method == "exit" and "--exit-never" not in sys.argv:
        print("fake server exiting", file=sys.stderr, flush=True)
        sys.exit(0)
    if method == "shutdown" and "--publish-on-shutdown" in sys.argv:
        late = "file://" + served_root + "/src/late.rs"
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": late, "diagnostics": [{"range": {"start": {"line": 0, "character": 0},
                                                    "end": {"line": 0, "character": 1}},
                                          "severity": 2, "message": "late"}]}})
    if method == "textDocument/hover" and "--hover-never" in sys.argv:
        continue
    if method is None:
        # A response to a request of ours: `--ask`'s is said back.
        if ASK and mid == 4000:
            send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                "uri": last_uri, "diagnostics": [{"range": {"start": {"line": 0, "character": 0},
                                                            "end": {"line": 0, "character": 1}},
                                                  "severity": 3,
                                                  "message": "answered: " + json.dumps(m.get("result"))}]}})
        if mid == 5000:
            notes.append("registered")
            report()
        elif isinstance(mid, int) and mid > 5100:
            notes.append("unregistered " + unwatching.pop(mid))
            report()
        continue
    if method == "workspace/didChangeWatchedFiles":
        for c in m["params"]["changes"]:
            name = c["uri"].rsplit("/", 1)[-1]
            notes.append("watched: %s %s" % (["", "created", "changed", "deleted"][c["type"]], name))
        report()
        continue
    if LINTER:
        lint(method, mid, m)
        continue
    if VUE:
        vue(method, mid, m)
        continue
    if method == "initialize" and "--refuse" in sys.argv:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32603,
              "message": "Could not find a valid TypeScript installation."}})
        break
    if method == "initialize":
        root_uri = m["params"].get("rootUri")
        snippet_support = bool(m["params"].get("capabilities", {}).get("textDocument", {})
                               .get("completion", {}).get("completionItem", {}).get("snippetSupport"))
        if "initializationOptions" in m["params"]:
            notes.append("init: " + json.dumps(m["params"]["initializationOptions"], sort_keys=True))
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": {
            "completionProvider": dict({"triggerCharacters": ["."]},
                                       **({"resolveProvider": True} if "--resolve" in sys.argv else {})),
            "hoverProvider": True, "definitionProvider": True,
            "renameProvider": True, "referencesProvider": True,
            "codeActionProvider": True,
            "documentFormattingProvider": "--no-format" not in sys.argv,
            "typeDefinitionProvider": True, "implementationProvider": True,
            "declarationProvider": True, "documentSymbolProvider": True,
            "workspaceSymbolProvider": True, "inlayHintProvider": True,
            "experimental": {"runnables": {"kinds": ["cargo"]}},
            **({"textDocumentSync": dict(
                   {"openClose": True, "change": 2 if "--incremental" in sys.argv else 1},
                   **({"save": {"includeText": True}} if "--save-text" in sys.argv else
                      {"save": True} if "--save" in sys.argv else {}))}
               if {"--incremental", "--save", "--save-text"} & set(sys.argv) else {}),
            **({"diagnosticProvider": {"interFileDependencies": True, "workspaceDiagnostics": True}}
               if "--workspace-pull" in sys.argv else {}),
            **({"signatureHelpProvider": {"triggerCharacters": ["(", ","]}}
               if "--signature" in sys.argv else {})}}})
    elif method == "initialized":
        if WATCHES:
            send({"jsonrpc": "2.0", "id": 5000, "method": "client/registerCapability", "params": {
                "registrations": [{"id": rid, "method": "workspace/didChangeWatchedFiles",
                                   "registerOptions": {"watchers": [watcher(*w) for w in ws]}}
                                  for rid, ws in WATCHES.items()]}})
        send({"jsonrpc": "2.0", "id": 1000, "method": "window/workDoneProgress/create",
              "params": {"token": "ws"}})
        send({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "ws", "value": {
            "kind": "begin", "title": "Loading workspace", "percentage": 0}}})
        send({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "ws", "value": {
            "kind": "report", "message": "3/12", "percentage": 50}}})
    elif method == "textDocument/didChange":
        if late_edit is not None:
            send(late_edit)
            late_edit = None
        uri = m["params"]["textDocument"]["uri"]
        text = docs.get(uri, "")
        for change in m["params"]["contentChanges"]:
            if "range" in change:
                ranged += 1
                r = change["range"]
                a, b = offset_of(text, r["start"]), offset_of(text, r["end"])
                text = text[:a] + change["text"] + text[b:]
            else:
                text = change["text"]
        docs[uri] = text
        if "@echo" in text:
            send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                "uri": uri, "diagnostics": [{"range": {"start": {"line": 0, "character": 0},
                                                       "end": {"line": 0, "character": 1}},
                                             "severity": 3,
                                             "message": "ranged %d: %s" % (ranged, json.dumps(text))}]}})
        if "@crash" in text:
            print("fake server crashing", file=sys.stderr, flush=True)
            sys.exit(3)
        for rid in re.findall(r"@unwatch (\w+)", text):
            if rid in WATCHES and rid not in unwatching.values():
                req = 5101 + len(unwatching)
                unwatching[req] = rid
                send({"jsonrpc": "2.0", "id": req, "method": "client/unregisterCapability", "params": {
                    "unregisterations": [{"id": rid, "method": "workspace/didChangeWatchedFiles"}]}})
        if not ended:
            ended = True
            send({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "ws", "value": {
                "kind": "end"}}})
            send({"jsonrpc": "2.0", "method": "window/showMessage", "params": {
                "type": 2, "message": "the warning"}})
            send({"jsonrpc": "2.0", "method": "window/logMessage", "params": {
                "type": 4, "message": "the log line"}})
        if "!!" in text:
            send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                "uri": uri,
                "diagnostics": [{"range": {"start": {"line": i, "character": 0}, "end": {"line": i, "character": 1}},
                                 "severity": 1, "message": "expected SEMICOLON"}
                                for i, line in enumerate(text.split("\n")) if line]}})
    elif method == "textDocument/didOpen":
        uri = m["params"]["textDocument"]["uri"]
        docs[uri] = m["params"]["textDocument"]["text"]
        if save_test:
            (save_test / (Path(uri).name + ".open")).touch()
        last_uri = uri
        if first_uri is None:
            first_uri = uri
        if "@crash-open" in docs[uri]:
            print("fake server crashing", file=sys.stderr, flush=True)
            sys.exit(3)
        diags = [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}},
                  "severity": 1, "message": "boom"}]
        text = docs[uri]
        if "@long" in text:
            # A TypeScript-shaped error: its reasons on the lines after.
            ln = text.split("\n").index(next(l for l in text.split("\n") if "@long" in l))
            diags.append({"range": {"start": {"line": ln, "character": 0}, "end": {"line": ln, "character": 2}},
                          "severity": 1, "source": "ts", "code": 2322,
                          "message": "Type 'A' is not assignable to type 'B'.\n  Property 'b' is missing in type 'A'."})
        if "@wide" in text:
            # A TypeScript error spelled out in full (`noErrorTruncation`):
            # a first line far wider than a pane.
            ln = text.split("\n").index(next(l for l in text.split("\n") if "@wide" in l))
            diags.append({"range": {"start": {"line": ln, "character": 4}, "end": {"line": ln, "character": 7}},
                          "severity": 1, "source": "ts", "code": 2322,
                          "message": "Type '{ " + "; ".join(f"field{i}: string" for i in range(30)) + " }' is not assignable to type 'B'."})
        if uri == first_uri:
            diags += noted()
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": uri, "diagnostics": diags}})
        if ASK and not asked:
            asked = True
            send({"jsonrpc": "2.0", "id": 4000, "method": ASK, "params": {}})
        if "@workspace" in text:
            # A file beside it the client never sent: rust-analyzer's
            # check speaks of every file it looked at.
            other = uri.rsplit("/", 1)[0] + "/other.rs"
            send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                "uri": other,
                "diagnostics": [{"range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}},
                                 "severity": 2, "source": "rustc", "code": "E0425",
                                 "message": "cannot find value `nope`"}]}})
    elif method == "textDocument/completion":
        p = m["params"]
        if "--mid-word" in sys.argv:
            items = [{"label": "hello", "textEdit": {"newText": "hello", "range": {
                "start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}}}}]
        elif char_before(p["textDocument"]["uri"], p["position"]) == ".":
            # TypeScript's shapes: an edit over the `.` (or `?.`) typed,
            # putting it again; and one putting `?.` over a `.`.
            pos = p["position"]
            dot = char_before(p["textDocument"]["uri"], {"line": pos["line"], "character": pos["character"] - 1})
            lead = "?." if dot == "?" else "."
            edit = lambda label, new, start: {"label": label, "kind": 2, "filterText": new, "textEdit": {
                "newText": new, "range": {"start": {"line": pos["line"], "character": start}, "end": pos}}}
            c = pos["character"]
            items = [edit("member_a", lead + "member_a", c - len(lead)), {"label": "member_b", "kind": 2}]
            if lead == ".":
                items.append(edit("member_c", "?.member_c", c - 1))
        elif "--signature" in sys.argv:
            items = [{"label": "pair", "kind": 3, "detail": "fn pair(a: i32, b: &str) -> bool",
                      "documentation": "docs of pair"},
                     {"label": "none", "kind": 3, "documentation": "docs of none"}]
            if snippet_support:
                items.append({"label": "pair_snip(…)", "kind": 3, "filterText": "pair_snip",
                              "documentation": "docs of pair_snip",
                              "insertText": "pair_snip(${1:a}, ${2:b})$0", "insertTextFormat": 2})
        elif "--snippets" in sys.argv and not snippet_support:
            items = [{"label": "nosnippets", "kind": 3}]
        elif "--snippets" in sys.argv:
            snip = lambda label, body, **kw: dict({"label": label, "kind": 15,
                                                   "insertText": body, "insertTextFormat": 2}, **kw)
            pos = p["position"]
            items = [snip("zfor", "zfor ${1:x} in ${2:iter} {\n\t$0\n}"),
                     snip("zpair", "zpair(${1:a}, ${1:a})$0"),
                     snip("zchoice", "${1|pub,pub(crate),priv|} fn ${2:name}()"),
                     snip("znest", "znest(${1:first ${2:second}})"),
                     snip("zvars", "zvars // $TM_FILENAME"),
                     snip("zbroken", "zbroken(${1:unclosed"),
                     snip("zasis", "zasis {\n\tb\n}", insertTextMode=1),
                     {"label": "zedit", "kind": 3, "insertTextFormat": 2,
                      "textEdit": {"newText": "zedit(${1:arg})", "range": {
                          "start": {"line": pos["line"], "character": max(0, pos["character"] - 2)},
                          "end": pos}}}]
        elif "--secret-items" in sys.argv:
            items = [{"label": '"MIIEvSecretKeyMaterial"', "insertText": "help_mii", "kind": 21},
                     {"label": "help sk_live_9f", "insertText": "help_live", "kind": 21,
                      "detail": "key sk_live_9f"}]
        elif "--resolve" in sys.argv:
            items = [{"label": l, "kind": k, "data": {"n": i}} for i, (l, k) in
                     enumerate([("hello_world", 3), ("help", 3), ("MIIEvSecretKeyMaterial", 6)])]
        else:
            items = [{"label": "hello_world", "kind": 3, "insertText": "hello_world"},
                     {"label": "help", "kind": 3}]
        send({"jsonrpc": "2.0", "id": mid, "result": {"isIncomplete": False, "items": items}})
    elif method == "textDocument/signatureHelp" and "--signature-never" in sys.argv:
        pass
    elif method == "textDocument/signatureHelp":
        p = m["params"]
        text = docs.get(p["textDocument"]["uri"], "")
        at = offset_of(text, p["position"])
        depth, commas, open_at = 0, 0, None
        for i in range(at - 1, -1, -1):
            c = text[i]
            if c == ")":
                depth += 1
            elif c == "(" and depth == 0:
                open_at = i
                break
            elif c == "(":
                depth -= 1
            elif c == "," and depth == 0:
                commas += 1
        name = re.search(r"(\w*)$", text[:open_at]).group(1) if open_at is not None else ""
        sigs = SIGS.get(name)
        ctx = p.get("context") or {}
        active = 0
        if ctx.get("isRetrigger") and ctx.get("activeSignatureHelp"):
            active = ctx["activeSignatureHelp"].get("activeSignature", 0)
        send({"jsonrpc": "2.0", "id": mid, "result": None if not sigs else
              {"signatures": sigs, "activeSignature": active, "activeParameter": commas}})
    elif method == "completionItem/resolve" and "--resolve-never" in sys.argv:
        pass
    elif method == "completionItem/resolve":
        it = dict(m["params"])
        it["detail"] = "fn %s()" % it["label"]
        it["documentation"] = {"kind": "markdown",
                               "value": "docs for %s\n\nsee MIIEvSecretKeyMaterial" % it["label"]}
        send({"jsonrpc": "2.0", "id": mid, "result": it})
    elif method == "textDocument/hover":
        send({"jsonrpc": "2.0", "id": mid, "result": {"contents": {"kind": "markdown",
              "value": "the hover\n\nreturns Widget"}}})
    elif method == "textDocument/implementation":
        uri = m["params"]["textDocument"]["uri"]
        link = lambda ln: {"targetUri": uri,
                           "targetRange": {"start": {"line": ln, "character": 0}, "end": {"line": ln, "character": 2}},
                           "targetSelectionRange": {"start": {"line": ln, "character": 0}, "end": {"line": ln, "character": 2}}}
        send({"jsonrpc": "2.0", "id": mid, "result": [link(0), link(1)]})
    elif method == "textDocument/declaration":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": mid, "result": {"uri": uri, "range": {
            "start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}}}})
    elif method == "textDocument/documentSymbol":
        r = lambda ln, ch: {"start": {"line": ln, "character": ch}, "end": {"line": ln, "character": ch + 4}}
        send({"jsonrpc": "2.0", "id": mid, "result": [
            {"name": "main", "kind": 12, "detail": "fn()", "range": r(0, 0), "selectionRange": r(0, 3),
             "children": [{"name": "inner", "kind": 13, "range": r(1, 4), "selectionRange": r(1, 4)}]}]})
    elif method == "workspace/symbol":
        q = m["params"]["query"].lower()
        loc = lambda ln, ch: {"uri": last_uri, "range": {"start": {"line": ln, "character": ch},
                                                          "end": {"line": ln, "character": ch + 1}}}
        found = [{"name": "Widget", "kind": 23, "location": loc(1, 0), "containerName": "crate"},
                 {"name": "widget_fn", "kind": 12, "location": loc(0, 3)}]
        send({"jsonrpc": "2.0", "id": mid, "result": [s for s in found if q in s["name"].lower()]})
    elif method == "textDocument/didSave":
        p = m["params"]
        if save_test:
            (save_test / (Path(p["textDocument"]["uri"]).name + ".saved")).touch()
        said = "saved with %s" % json.dumps(p["text"]) if "text" in p else "saved without its text"
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": p["textDocument"]["uri"],
            "diagnostics": [{"range": {"start": {"line": 0, "character": 0},
                                       "end": {"line": 0, "character": 1}},
                             "severity": 3, "message": said}]}})
    elif method == "workspace/diagnostic":
        pulls += 1
        uri = root_uri.rstrip("/") + "/src/pulled.rs"
        had = {p["uri"]: p["value"] for p in m["params"].get("previousResultIds", [])}
        said = ("had " + had[uri]) if uri in had else "pulled"
        send({"jsonrpc": "2.0", "id": mid, "result": {"items": [
            {"kind": "full", "uri": uri, "resultId": "r%d" % pulls, "items": [
                {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}},
                 "severity": 2, "message": "%s (%d)" % (said, pulls)}]},
            {"kind": "unchanged", "uri": uri.replace("pulled", "same"), "resultId": "s"}]}})
    elif method == "textDocument/diagnostic":
        send({"jsonrpc": "2.0", "id": mid, "result": {"kind": "full", "items": []}})
    elif method == "experimental/runnables":
        root = path_of(root_uri) if root_uri else "/"
        line = m["params"].get("position", {}).get("line", 0)
        cargo = lambda label, args, exe: {"label": label, "kind": "cargo", "args": {
            "cwd": root, "workspaceRoot": root, "overrideCargo": None,
            "cargoArgs": args, "executableArgs": exe, "environment": {}}}
        send({"jsonrpc": "2.0", "id": mid, "result": [
            cargo("test tests::at_line_%d" % line, ["test", "--package", "fake", "--lib"],
                  ["tests::at_line_%d" % line, "--exact"]),
            cargo("cargo check -p fake", ["check", "-p", "fake"], []),
            {"label": "a shell one", "kind": "shell",
             "args": {"program": "make", "args": ["it all"], "cwd": root}},
            {"label": "unknown", "kind": "other", "args": {}}]})
    elif method == "textDocument/inlayHint":
        send({"jsonrpc": "2.0", "id": mid, "result": [
            {"position": {"line": 0, "character": 7}, "label": ": i32", "paddingLeft": False},
            {"position": {"line": 1, "character": 0}, "label": [{"value": "x"}, {"value": "y"}],
             "paddingRight": True}]})
    elif method == "textDocument/definition":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": mid, "result": [{"uri": uri, "range": {
            "start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 2}}}]})
    elif method == "textDocument/rename":
        p = m["params"]
        uri = p["textDocument"]["uri"]
        lines = docs.get(uri, "").split("\n")
        ln, ch = p["position"]["line"], p["position"]["character"]
        line = lines[ln] if ln < len(lines) else ""
        a = ch
        while a > 0 and (line[a - 1].isalnum() or line[a - 1] == "_"):
            a -= 1
        b = ch
        while b < len(line) and (line[b].isalnum() or line[b] == "_"):
            b += 1
        word = line[a:b]
        changes = {uri: [
            {"range": {"start": {"line": ln, "character": a}, "end": {"line": ln, "character": b}},
             "newText": p["newName"]},
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
             "newText": "// renamed\n"}]}
        # The word in every other document it was sent, as a server that
        # knows the workspace renames it there too — by the text it was
        # sent, so a document it was not told of an edit to is renamed
        # in the wrong place.
        indexed = dict(docs)
        if "--index-sibling" in sys.argv:
            # A workspace index can also return locations in closed files.
            sibling = uri.rsplit("/", 1)[0] + "/lib.rs"
            indexed.setdefault(sibling, Path(path_of(sibling)).read_text())
        for other, text in indexed.items():
            if other == uri or not word:
                continue
            for i, l in enumerate(text.split("\n")):
                for mt in re.finditer(r"\b" + re.escape(word) + r"\b", l):
                    changes.setdefault(other, []).append(
                        {"range": {"start": {"line": i, "character": mt.start()},
                                   "end": {"line": i, "character": mt.end()}},
                         "newText": p["newName"]})
        reply = {"jsonrpc": "2.0", "id": mid, "result": {"changes": changes}}
        if "--rename-after-change" in sys.argv:
            # Answer for the old text only once the client has sent new text.
            late_edit = reply
        else:
            send(reply)
    elif method == "textDocument/references":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": mid, "result": [
            {"uri": uri, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}}},
            {"uri": uri, "range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}}}]})
    elif method == "textDocument/typeDefinition":
        uri = m["params"]["textDocument"]["uri"]
        send({"jsonrpc": "2.0", "id": mid, "result": {"uri": uri, "range": {
            "start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}}}})
    elif method == "textDocument/codeAction":
        p = m["params"]
        uri = p["textDocument"]["uri"]
        ln = p["range"]["start"]["line"]
        lines = docs.get(uri, "").split("\n")
        end = len(lines[ln]) if ln < len(lines) else 0
        offered = [
            {"title": "Add semicolon", "kind": "quickfix", "edit": {"changes": {uri: [
                {"range": {"start": {"line": ln, "character": end}, "end": {"line": ln, "character": end}},
                 "newText": ";"}]}}},
            {"title": "Run the command", "command": "fake.apply", "arguments": [uri]}]
        if "--actions-two-files" in sys.argv:
            sibling = uri.rsplit("/", 1)[0] + "/other.rs"
            changes = offered[0]["edit"]["changes"]
            changes[sibling] = changes[uri]
        at = next((i for i in range(min(ln, len(lines) - 1), -1, -1) if "await " in lines[i]), None)
        if at is not None and ln + 1 < len(lines):
            col = lines[at].index("await ")
            old = "\n".join([lines[at][col:]] + lines[at + 1:ln + 2])
            offered.insert(0, {"title": "Remove unnecessary 'await'", "kind": "quickfix", "edit": {"changes": {uri: [
                {"range": {"start": {"line": at, "character": col},
                           "end": {"line": ln + 1, "character": len(lines[ln + 1])}},
                 "newText": old.replace("await ", "", 1)}]}}})
        reply = {"jsonrpc": "2.0", "id": mid, "result": offered}
        if "--reverse-actions" in sys.argv:
            if first_action is None:
                first_action = reply
                continue
            send(reply)
            send(first_action)
            first_action = None
            notes.append("actions reversed")
            report()
        elif delay_action:
            delay_action = False
            late_edit = reply
        else:
            send(reply)
    elif method == "workspace/executeCommand" and m["params"]["command"] == "typescript.tsserverRequest":
        # What Vue's server relays (lsp-servers.md Decision 9): echoed.
        send({"jsonrpc": "2.0", "id": mid, "result": {"body": {"echo": m["params"]["arguments"]}}})
    elif method == "workspace/executeCommand":
        uri = m["params"]["arguments"][0]
        send({"jsonrpc": "2.0", "id": mid, "result": None})
        send({"jsonrpc": "2.0", "id": 2000, "method": "workspace/applyEdit", "params": {
            "label": "the command", "edit": {"documentChanges": [{"textDocument": {"uri": uri, "version": None},
                "edits": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
                           "newText": "// applied\n"}]}]}}})
    elif method == "textDocument/formatting":
        uri = m["params"]["textDocument"]["uri"]
        text = docs.get(uri, "")
        lines = text.split("\n")
        if save_test:
            name = Path(uri).name
            (save_test / (name + ".format")).touch()
            if "@silent" in text:
                continue
            if "@late" in text:
                if late_format is None:
                    late_format = mid
                else:
                    send({"jsonrpc": "2.0", "id": mid, "result": []})
                continue
            if "@reverse" in text:
                at = {"line": 0, "character": 0}
                formats.append((mid, name))
                if len(formats) == 2:
                    for request_id, file_name in reversed(formats):
                        send({"jsonrpc": "2.0", "id": request_id, "result": [
                            {"range": {"start": at, "end": at}, "newText": file_name + ": "}]})
                continue
            formats.append((mid, name))
            if len(formats) == 1:
                continue
            send({"jsonrpc": "2.0", "id": formats[0][0],
                  "error": {"code": -32603, "message": "first refused"}})
            (save_test / "second").write_text(name)
            deadline = time.monotonic() + 15
            while not (save_test / "release").exists() and time.monotonic() < deadline:
                time.sleep(.01)
        if "@minified" in text:
            edits = []
            for row, line in enumerate(lines):
                col = 0
                for ch in line:
                    col += len(ch.encode("utf-16-le")) // 2
                    if ch == ";":
                        at = {"line": row, "character": col}
                        edits.append({"range": {"start": at, "end": at}, "newText": " "})
            send({"jsonrpc": "2.0", "id": mid, "result": edits})
            continue
        send({"jsonrpc": "2.0", "id": mid, "result": [
            {"range": {"start": {"line": 0, "character": 0},
                       "end": {"line": len(lines) - 1, "character": len(lines[-1])}},
             "newText": "// formatted\n" + text}]})
    elif mid is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": None})
