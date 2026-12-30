import { describe, expect, it } from "vitest";
import {
  buildInitialSkillMarkdown,
  parseSkillFrontmatter,
  updateSkillFrontmatter,
} from "@/lib/skillFrontmatter";

describe("skillFrontmatter", () => {
  it("updates name and description while preserving unowned fields, comments, and body", () => {
    const input = [
      "---",
      "# Keep this comment",
      "name: Old Name",
      "description: Old description",
      "tags:",
      "  - alpha",
      "  - beta",
      "metadata:",
      '  author: "team:core"',
      "---",
      "",
      "# Heading",
      "",
      "Body text stays **exactly** the same.",
      "",
    ].join("\n");

    const updated = updateSkillFrontmatter(input, {
      name: "New Name",
      description: "Updated: with colon",
    });

    expect(updated).toContain("# Keep this comment");
    expect(updated).toContain("tags:\n  - alpha\n  - beta");
    expect(updated).toContain('  author: "team:core"');
    expect(updated).toContain("Body text stays **exactly** the same.");

    const parsed = parseSkillFrontmatter(updated);
    expect(parsed.valid).toBe(true);
    expect(parsed.name).toBe("New Name");
    expect(parsed.description).toBe("Updated: with colon");
  });

  it("prepends frontmatter when markdown has none", () => {
    const body = "# Plain Skill\n\nSome instructions.\n";
    const updated = updateSkillFrontmatter(body, {
      name: "Plain Skill",
      description: "Added desc",
    });
    const parsed = parseSkillFrontmatter(updated);
    expect(parsed.hasFrontmatter).toBe(true);
    expect(parsed.valid).toBe(true);
    expect(parsed.name).toBe("Plain Skill");
    expect(parsed.description).toBe("Added desc");
    expect(parsed.body).toBe("\n# Plain Skill\n\nSome instructions.\n");
  });

  it("preserves invalid YAML frontmatter verbatim instead of overwriting", () => {
    const broken = "---\nname: [unterminated\n---\n\nBody\n";
    const parsed = parseSkillFrontmatter(broken);
    expect(parsed.hasFrontmatter).toBe(true);
    expect(parsed.valid).toBe(false);
    expect(updateSkillFrontmatter(broken, { name: "Safe" })).toBe(broken);
  });

  it("preserves CRLF line endings and untouched fields when only description changes", () => {
    const input =
      "---\r\nname: 'Keep Single Quotes'\r\ndescription: Old\r\nextra: 42\r\n---\r\n\r\nHello\r\n";
    const updated = updateSkillFrontmatter(input, { description: "New Desc" });
    expect(updated).toContain("name: 'Keep Single Quotes'");
    expect(updated).toContain("extra: 42");
    expect(updated).toContain("\r\n\r\nHello\r\n");
    expect(parseSkillFrontmatter(updated).description).toBe("New Desc");
  });

  it("builds valid starter SKILL.md", () => {
    const md = buildInitialSkillMarkdown("Helper", "Helps with things");
    const parsed = parseSkillFrontmatter(md);
    expect(parsed.valid).toBe(true);
    expect(parsed.name).toBe("Helper");
    expect(parsed.description).toBe("Helps with things");
  });
});
