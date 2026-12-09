/** Line endings for plain folder files. The editor itself only knows `\n`. */

export function editorText(content: string): string {
  return content.replace(/\r\n?/g, "\n");
}

/**
 * Put a mixed file's own line endings back on an edited draft. Unchanged lines
 * at either end keep theirs; new lines take the ending above them.
 */
export function keepLineEndings(source: string, draft: string): string {
  const endings = source.match(/\r\n|\r|\n/g) ?? [];
  const before = editorText(source).split("\n");
  const after = draft.split("\n");
  const shared = Math.min(before.length, after.length);
  let top = 0;
  while (top < shared && before[top] === after[top]) top += 1;
  let bottom = 0;
  while (
    bottom < shared - top &&
    before[before.length - 1 - bottom] === after[after.length - 1 - bottom]
  ) {
    bottom += 1;
  }
  const shift = before.length - after.length;
  let previous = endings[0] ?? "\n";
  let text = "";
  for (let line = 0; line < after.length; line += 1) {
    text += after[line];
    if (line === after.length - 1) break;
    if (line < top) previous = endings[line] ?? previous;
    else if (line >= after.length - bottom) previous = endings[line + shift] ?? previous;
    text += previous;
  }
  return text;
}
