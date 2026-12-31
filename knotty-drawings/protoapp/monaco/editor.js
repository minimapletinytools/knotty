import * as monaco from "monaco-editor/editor/editor.api.js";
import "monaco-editor/editor/standalone/browser/standaloneLanguages.js";
self.MonacoEnvironment = { getWorker: () => new Worker(new URL("./editor.worker.js", import.meta.url), { type: "module" }) };
monaco.languages.register({ id: "knot" });
monaco.languages.setMonarchTokensProvider("knot", {
  tokenizer: {
    root: [
      [/--.*/, "comment"], [/\{-/, "comment", "@comment"], [/"([^"\\]|\\.)*"/, "string"],
      // A `#` directly after a name is an operator; only a `#` on its own starts an annotation.
      [/^import\b/, "keyword", "@import"], [/[a-z_]\w*#/, ""], [/#[a-z_]\w*/, "annotation"], [/\b(module|import|data|type|forall|class|instance|deriving|where|let|in|if|then|else|case|of|do|infixl|infixr|infix)\b/, "keyword"],
      [/\b[A-Z]\w*/, "type.identifier"], [/\b(0x[\da-fA-F]+|\d+(\.\d+)?)/, "number"],
    ],
    // `qualified`, `as` and `hiding` are keywords only here; an import's name
    // list may continue on indented lines.
    import: [
      [/^(?=\S)/, "", "@pop"], [/--.*/, "comment"], [/\b(qualified|as|hiding)\b/, "keyword"],
      [/\b[A-Z]\w*/, "type.identifier"],
    ],
    comment: [[/\{-/, "comment", "@push"], [/-\}/, "comment", "@pop"], [/./, "comment"]],
  },
});

// `onEdit` hears only the user's typing; `set` applies published source as a
// minimal edit so the cursor and scroll position survive. `fit` grows the
// editor to its content so a scrolling page, not the editor, scrolls.
// lineLimit: lines longer than this get a warning; onLint(count) hears how many there are.
export function create(host, source, onEdit, { readOnly = false, fit = false, lineLimit = 0, onLint } = {}) {
  const editor = monaco.editor.create(host, { value: source, language: "knot",
    ariaLabel: "Knot source", automaticLayout: true, minimap: { enabled: false },
    scrollBeyondLastLine: false, fontSize: 12, lineNumbersMinChars: 3,
    readOnly, domReadOnly: readOnly, ...(readOnly && { renderLineHighlight: "none" }),
    ...(lineLimit && { rulers: [lineLimit] }),
    ...(fit && { wordWrap: "on", scrollbar: { vertical: "hidden", alwaysConsumeMouseWheel: false } }) });
  const model = editor.getModel();
  if (fit) {
    const resize = () => { host.style.height = editor.getContentHeight() + "px"; };
    editor.onDidContentSizeChange(resize);
    resize();
  }
  // The line-length lint runs on every change to the text, whoever made it:
  // typing here, or an edit from the drawing that rewrote the source.
  function lint() {
    if (!lineLimit) return;
    const long = [];
    for (let line = 1; line <= model.getLineCount(); line++) {
      const length = model.getLineLength(line);
      if (length > lineLimit) long.push({ severity: monaco.MarkerSeverity.Warning,
        message: `This line is ${length} characters long. Keep lines to ${lineLimit}.`,
        startLineNumber: line, startColumn: lineLimit + 1, endLineNumber: line, endColumn: length + 1 });
    }
    monaco.editor.setModelMarkers(model, "knot-lint", long);
    onLint?.(long.map(marker => marker.startLineNumber));
  }
  let applying = false;
  model.onDidChangeContent(() => { lint(); if (!applying) onEdit?.(model.getValue()); });
  lint();
  return {
    value: () => model.getValue(),
    set(next) {
      const before = model.getValue();
      let first = 0;
      while (first < before.length && first < next.length && before[first] === next[first]) first++;
      let oldEnd = before.length, newEnd = next.length;
      while (oldEnd > first && newEnd > first && before[oldEnd - 1] === next[newEnd - 1]) { oldEnd--; newEnd--; }
      const start = model.getPositionAt(first);
      applying = true;
      try {
        model.applyEdits([{ range: monaco.Range.fromPositions(start, model.getPositionAt(oldEnd)),
          text: next.slice(first, newEnd), forceMoveMarkers: true }]);
      } finally { applying = false; }
      if (!editor.hasTextFocus()) editor.revealLineInCenterIfOutsideViewport(start.lineNumber);
    },
    // errors: [{ line, column, message }], 1-based.
    markers(errors) {
      monaco.editor.setModelMarkers(model, "knot", errors.map(({ line, column, message }) => {
        line = Math.min(Math.max(line, 1), model.getLineCount());
        column = Math.min(Math.max(column, 1), model.getLineMaxColumn(line));
        const word = model.getWordAtPosition({ lineNumber: line, column });
        return { severity: monaco.MarkerSeverity.Error, message,
          startLineNumber: line, startColumn: word?.startColumn ?? column,
          endLineNumber: line, endColumn: word?.endColumn ?? model.getLineMaxColumn(line) };
      }));
    },
  };
}
