import { isMap, isPair, isScalar, parseDocument, stringify } from "yaml";

export interface ParsedSkillFrontmatter {
  hasFrontmatter: boolean;
  valid: boolean;
  name?: string;
  description?: string;
  body: string;
}

interface SplitFrontmatter {
  bom: string;
  newline: string;
  yamlContent: string;
  openingEnd: number;
  yamlStart: number;
  yamlEnd: number;
  closingLineStart: number;
  closingLineEnd: number;
  body: string;
}

const FRONTMATTER_DELIMITER = "---";

function splitFrontmatter(markdown: string): SplitFrontmatter | null {
  const bom = markdown.startsWith("\uFEFF") ? "\uFEFF" : "";
  const source = bom ? markdown.slice(1) : markdown;
  const newline = source.includes("\r\n") ? "\r\n" : "\n";

  // Find end of first line
  const firstBreak = source.indexOf("\n");
  if (firstBreak === -1) return null;
  const firstLine = source.slice(0, firstBreak).replace(/\r$/, "");
  if (firstLine.trim() !== FRONTMATTER_DELIMITER) return null;

  const openingEnd = firstBreak + 1;
  let pos = openingEnd;

  while (pos <= source.length) {
    const nextBreak = source.indexOf("\n", pos);
    const lineEnd = nextBreak === -1 ? source.length : nextBreak;
    const rawLine = source.slice(pos, lineEnd).replace(/\r$/, "");
    if (rawLine.trim() === FRONTMATTER_DELIMITER) {
      const closingLineStart = pos;
      const closingLineEnd = nextBreak === -1 ? source.length : nextBreak + 1;
      return {
        bom,
        newline,
        yamlContent: source.slice(openingEnd, closingLineStart),
        openingEnd,
        yamlStart: openingEnd,
        yamlEnd: closingLineStart,
        closingLineStart,
        closingLineEnd,
        body: source.slice(closingLineEnd),
      };
    }
    if (nextBreak === -1) break;
    pos = nextBreak + 1;
  }

  return null;
}

function formatYamlScalarValue(value: string): string {
  const serialized = stringify(value, { lineWidth: 0 }).trimEnd();
  return serialized.length > 0 ? serialized : '""';
}

function readStringValue(value: unknown): string | undefined {
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") {
    return String(value);
  }
  return undefined;
}

/**
 * Safely parse SKILL.md YAML frontmatter using the `yaml` package without
 * losing track of unowned fields or raw body content.
 */
export function parseSkillFrontmatter(
  markdown: string,
): ParsedSkillFrontmatter {
  const split = splitFrontmatter(markdown);
  if (!split) {
    const body = markdown.startsWith("\uFEFF") ? markdown.slice(1) : markdown;
    return {
      hasFrontmatter: false,
      valid: true,
      body,
    };
  }

  if (!split.yamlContent.trim()) {
    return {
      hasFrontmatter: true,
      valid: true,
      body: split.body,
    };
  }

  const doc = parseDocument(split.yamlContent);
  if (doc.errors.length > 0) {
    return {
      hasFrontmatter: true,
      valid: false,
      body: split.body,
    };
  }

  if (!doc.contents) {
    return {
      hasFrontmatter: true,
      valid: true,
      body: split.body,
    };
  }

  if (!isMap(doc.contents)) {
    return {
      hasFrontmatter: true,
      valid: false,
      body: split.body,
    };
  }

  const json = doc.toJS() as Record<string, unknown> | null;
  if (!json || typeof json !== "object" || Array.isArray(json)) {
    return {
      hasFrontmatter: true,
      valid: false,
      body: split.body,
    };
  }

  return {
    hasFrontmatter: true,
    valid: true,
    name: readStringValue(json.name),
    description: readStringValue(json.description),
    body: split.body,
  };
}

interface TextReplacement {
  start: number;
  end: number;
  text: string;
}

/**
 * Safely update `name` and/or `description` in SKILL.md YAML frontmatter while
 * preserving unowned fields, comments, formatting, line endings, and body.
 *
 * When existing frontmatter is invalid YAML, the original markdown is returned
 * unchanged so user data is never silently destroyed.
 */
export function updateSkillFrontmatter(
  markdown: string,
  patch: { name?: string; description?: string },
): string {
  const keysToUpdate: Array<{ key: "name" | "description"; value: string }> =
    [];
  if (patch.name !== undefined) {
    keysToUpdate.push({ key: "name", value: patch.name });
  }
  if (patch.description !== undefined) {
    keysToUpdate.push({ key: "description", value: patch.description });
  }
  if (keysToUpdate.length === 0) return markdown;

  const split = splitFrontmatter(markdown);
  if (!split) {
    const bom = markdown.startsWith("\uFEFF") ? "\uFEFF" : "";
    const body = bom ? markdown.slice(1) : markdown;
    const newline = body.includes("\r\n") ? "\r\n" : "\n";
    const lines = keysToUpdate.map(
      ({ key, value }) => `${key}: ${formatYamlScalarValue(value)}`,
    );
    const header = [
      FRONTMATTER_DELIMITER,
      ...lines,
      FRONTMATTER_DELIMITER,
    ].join(newline);
    if (!body) return `${bom}${header}${newline}`;
    const separator =
      body.startsWith("\n") || body.startsWith("\r\n") ? "" : newline;
    return `${bom}${header}${newline}${separator}${body}`;
  }

  const doc = parseDocument(split.yamlContent, { keepSourceTokens: true });
  if (doc.errors.length > 0) {
    // Preserve invalid user frontmatter verbatim rather than clobbering it.
    return markdown;
  }

  const source = split.bom ? markdown.slice(1) : markdown;
  const openSegment = source.slice(0, split.openingEnd);
  const closingSegment = source.slice(
    split.closingLineStart,
    split.closingLineEnd,
  );
  const bodySegment = source.slice(split.closingLineEnd);

  // Empty frontmatter block: just populate requested fields cleanly.
  if (!doc.contents) {
    const lines = keysToUpdate.map(
      ({ key, value }) => `${key}: ${formatYamlScalarValue(value)}`,
    );
    return `${split.bom}${openSegment}${lines.join(split.newline)}${split.newline}${closingSegment}${bodySegment}`;
  }

  if (!isMap(doc.contents)) {
    return markdown;
  }

  const replacements: TextReplacement[] = [];
  const additions: string[] = [];
  const yaml = split.yamlContent;

  for (const { key, value } of keysToUpdate) {
    const pair = doc.contents.items.find(
      (item) =>
        isPair(item) && isScalar(item.key) && String(item.key.value) === key,
    );

    if (!pair || !isPair(pair)) {
      additions.push(`${key}: ${formatYamlScalarValue(value)}`);
      continue;
    }

    const currentValue = isScalar(pair.value)
      ? readStringValue(pair.value.value)
      : undefined;
    if (currentValue === value) {
      // Unchanged — leave exact original bytes untouched.
      continue;
    }

    const keyRange = isScalar(pair.key) ? pair.key.range : undefined;
    const valRange = pair.value?.range;
    const formattedValue = formatYamlScalarValue(value);

    if (valRange && valRange[0] >= 0 && valRange[1] >= valRange[0]) {
      // Find the line end of the value's range while keeping trailing newline
      // and any inline comments untouched when safe.
      let replaceEnd = valRange[1];
      while (replaceEnd > valRange[0]) {
        const ch = yaml[replaceEnd - 1];
        if (ch === "\n" || ch === "\r") replaceEnd -= 1;
        else break;
      }

      const replaceStart = valRange[0];
      // For block scalars or empty values where range starts after newline/colon,
      // normalize spacing immediately after `:`.
      let start = replaceStart;
      let prefix = "";
      if (keyRange && isScalar(pair.key)) {
        const colonIdx = yaml.indexOf(":", keyRange[1]);
        if (colonIdx !== -1 && colonIdx < replaceStart) {
          const between = yaml.slice(colonIdx + 1, replaceStart);
          if (between.includes("\n") || between.includes("\r")) {
            start = colonIdx + 1;
            prefix = " ";
          }
        }
      }

      // Preserve inline comment only when replacing a single-line scalar.
      if (formattedValue.includes("\n")) {
        // Multi-line YAML scalar: place directly starting on next line indented by 2 spaces.
        const indented = formattedValue
          .split("\n")
          .map((line) => (line.length > 0 ? `  ${line}` : ""))
          .join(split.newline);
        if (keyRange) {
          const colonIdx = yaml.indexOf(":", keyRange[1]);
          if (colonIdx !== -1 && colonIdx < replaceStart) {
            replacements.push({
              start: colonIdx + 1,
              end: replaceEnd,
              text: `${split.newline}${indented}`,
            });
            continue;
          }
        }
      }

      replacements.push({
        start,
        end: replaceEnd,
        text: `${prefix}${formattedValue}`,
      });
    } else if (keyRange) {
      // Key existed with null/empty value (e.g. `description:`)
      const colonIdx = yaml.indexOf(":", keyRange[1]);
      if (colonIdx !== -1) {
        const lineEnd = yaml.indexOf("\n", colonIdx);
        const end =
          lineEnd === -1
            ? yaml.length
            : yaml[lineEnd - 1] === "\r"
              ? lineEnd - 1
              : lineEnd;
        replacements.push({
          start: colonIdx + 1,
          end,
          text: ` ${formattedValue}`,
        });
      }
    }
  }

  let nextYaml = yaml;
  // Apply replacements from end to start so earlier offsets remain valid.
  const sorted = [...replacements].sort((a, b) => b.start - a.start);
  for (const r of sorted) {
    nextYaml = nextYaml.slice(0, r.start) + r.text + nextYaml.slice(r.end);
  }

  if (additions.length > 0) {
    const needsLeadingNewline = nextYaml.length > 0 && !nextYaml.endsWith("\n");
    nextYaml =
      nextYaml +
      (needsLeadingNewline ? split.newline : "") +
      additions.join(split.newline) +
      split.newline;
  }

  return `${split.bom}${openSegment}${nextYaml}${closingSegment}${bodySegment}`;
}

/** Build starter SKILL.md content for creating a brand-new skill. */
export function buildInitialSkillMarkdown(
  name: string,
  description: string,
): string {
  const safeName = name.trim() || "my-skill";
  const safeDesc = description.trim();
  const lines = [
    FRONTMATTER_DELIMITER,
    `name: ${formatYamlScalarValue(safeName)}`,
    ...(safeDesc ? [`description: ${formatYamlScalarValue(safeDesc)}`] : []),
    FRONTMATTER_DELIMITER,
    "",
    `# ${safeName}`,
    "",
    safeDesc || "Describe when and how to use this skill.",
    "",
  ];
  return lines.join("\n");
}
