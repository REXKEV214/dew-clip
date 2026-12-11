// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test } from "vitest";
import { ReleaseNotes } from "./ReleaseNotes";

const releaseNotes = `### Fixed
- **Rename Tag dialog**: The Favorites **Rename Tag** dialog now has its panel background, shadow, and title instead of showing its field and buttons directly over the cards behind it. The tag name is selected when the dialog opens.
- **Renaming a tag**:
  - **Rename Tag** stays disabled until the name changes (changing only its case counts).
  - A name longer than 24 characters is refused with a message instead of being shortened silently.

### Upgrading
- **From 1.2.0 or later**: DewClip downloads 1.4.1 in the background and prompts you to **Install and Reopen**.

### Installer
- **File**: \`DewClip_1.4.1.dmg\` (Apple silicon, macOS 14+)`;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
});

const render = (markdown: string) => act(() => root.render(<ReleaseNotes markdown={markdown} />));

test("renders the DewClip release headings, nested changes, emphasis and installer filename", () => {
  render(releaseNotes);
  expect(host.textContent).not.toMatch(/\*\*|###|^\s*- /m);
  expect(Array.from(host.querySelectorAll(".update-notes-heading[role=heading][aria-level='3']"),
    (heading) => heading.textContent)).toEqual(["Fixed", "Upgrading", "Installer"]);
  expect(host.querySelector("ul > li > strong")?.textContent).toBe("Rename Tag dialog");
  expect(host.querySelectorAll("ul > li > ul > li")).toHaveLength(2);
  expect(host.querySelector("ul > li > ul > li > strong")?.textContent).toBe("Rename Tag");
  expect(host.querySelector("ul > li > code")?.textContent).toBe("DewClip_1.4.1.dmg");
});

test("nests mixed list styles three levels deep and separates blocks at blank lines", () => {
  render([
    "# Short heading",
    "A paragraph across",
    "two lines.",
    "  ",
    "- Parent",
    "  * Child",
    "    3. Grandchild",
    "    4. Another grandchild",
    "  + Another child",
    "- Sibling",
    "",
    "1. Separate list",
    "",
    "###### Last heading ######",
  ].join("\n"));
  expect(Array.from(host.children, (element) => element.tagName)).toEqual(["DIV", "P", "UL", "OL", "DIV"]);
  expect(host.querySelector("p")?.textContent).toBe("A paragraph across two lines.");
  const ordered = host.querySelector("ul > li > ul > li > ol");
  expect(ordered?.getAttribute("start")).toBe("3");
  expect(Array.from(ordered?.children ?? [], (item) => item.textContent)).toEqual(["Grandchild", "Another grandchild"]);
  expect(host.querySelectorAll("ul > li > ul > li")).toHaveLength(2);
  expect(host.querySelector("[aria-level='6']")?.textContent).toBe("Last heading");
});

test("shows only link text, supports escapes and leaves unmatched markers visible", () => {
  render("[**Details**](https://example.com/(changes)) and <https://example.com/notes>\n"
    + "\\*literal\\* \\_ \\` \\\\ \\[tag\\] **unclosed\n\n`unclosed code");
  expect(host.querySelector("a")).toBeNull();
  expect(host.querySelector("strong")?.textContent).toBe("Details");
  expect(Array.from(host.querySelectorAll("p"), (paragraph) => paragraph.textContent)).toEqual([
    "Details and https://example.com/notes *literal* _ ` \\ [tag] **unclosed",
    "`unclosed code",
  ]);
});

test("renders underscore strong and asterisk emphasis and keeps code spans literal", () => {
  render("__a *small* change__ _file_name_ `**code** \\* <https://example.com>`");
  expect(host.querySelector("strong > em")?.textContent).toBe("small");
  expect(host.textContent).toContain("_file_name_");
  expect(host.querySelector("code")?.textContent).toBe("**code** \\* <https://example.com>");
  expect(host.querySelector("code")?.children).toHaveLength(0);
});

test("renders HTML characters as text", () => {
  const markdown = '<img src=invalid alt=">**text**<"> <b>HTML</b>';
  render(markdown);
  expect(host.querySelector("img, b, strong")).toBeNull();
  expect(host.textContent).toBe(markdown);
});

test("renders nothing for an empty string", () => {
  render("");
  expect(host.childNodes).toHaveLength(0);
});
