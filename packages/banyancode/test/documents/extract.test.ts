import { describe, expect, test } from "bun:test"
import { extract, kindOf } from "../../src/documents/extract.js"
import { docx, pdf, zip } from "./files.js"

const relationships = (targets: Record<string, string>) =>
  `<Relationships>${Object.entries(targets)
    .map(([id, target]) => `<Relationship Id="${id}" Type="t" Target="${target}"/>`)
    .join("")}</Relationships>`

const workbook = (sheet: string, parts: Record<string, string> = {}) =>
  zip({
    "xl/workbook.xml": `<workbook><sheets><sheet name="Data &amp; more" r:id="rId1"/></sheets></workbook>`,
    "xl/_rels/workbook.xml.rels": relationships({ rId1: "worksheets/sheet1.xml" }),
    "xl/worksheets/sheet1.xml": `<worksheet><sheetData>${sheet}</sheetData></worksheet>`,
    ...parts,
  })

describe("documents", () => {
  test("recognizes documents by extension", () => {
    expect(["a.PDF", "b.docx", "c.pptm", "d.xlsx", "e.doc", "f.ts", "docx"].map(kindOf)).toEqual([
      "pdf",
      "word",
      "powerpoint",
      "excel",
      undefined,
      undefined,
      undefined,
    ])
  })

  test("marks PDF pages and says which have no text", async () => {
    expect(await extract("pdf", pdf(["Hello", ""]))).toBe(
      [
        "--- page 1 of 2 ---",
        "Hello",
        "--- page 2 of 2 ---",
        "[no text on this page: probably a scan or a picture]",
      ].join("\n"),
    )
  })

  test("keeps Word headings, lists, tabs, line breaks and tables", async () => {
    const text = (value: string) => `<w:r><w:t xml:space="preserve">${value}</w:t></w:r>`
    const body = [
      `<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr>${text("Goals &amp; &#x201C;dates&#8221;")}</w:p>`,
      `<w:p/>`,
      // The tab stop is a setting. Only the second tab is text.
      `<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr>${text("a")}<w:r><w:tab/></w:r>${text("b")}<w:r><w:br/></w:r>${text("c")}</w:p>`,
      `<w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr>${text("item")}</w:p>`,
      `<w:tbl><w:tr><w:tc><w:p>${text("left")}</w:p></w:tc><w:tc><w:p>${text("one")}</w:p><w:p>${text("two")}</w:p>`,
      `<w:tbl><w:tr><w:tc><w:p>${text("inner")}</w:p></w:tc></w:tr></w:tbl></w:tc></w:tr></w:tbl>`,
      `<w:p>${text("end")}</w:p>`,
    ]
    expect(await extract("word", docx(body.join("")))).toBe(
      ["## Goals & “dates”", "", "a\tb", "c", "- item", "left | one two inner", "end"].join("\n"),
    )
  })

  test("reads a Word text box once", async () => {
    const box = `<w:txbxContent><w:p><w:r><w:t>boxed</w:t></w:r></w:p></w:txbxContent>`
    const body = `<w:p><w:r><mc:AlternateContent><mc:Choice>${box}</mc:Choice><mc:Fallback>${box}</mc:Fallback></mc:AlternateContent></w:r></w:p>`
    expect(await extract("word", docx(body))).toBe("boxed")
  })

  test("lists slides in the order they are shown, with speaker notes", async () => {
    const slide = (text: string) => `<p:sld><a:p><a:r><a:t>${text}</a:t></a:r></a:p></p:sld>`
    const file = zip({
      "ppt/presentation.xml": `<p:presentation><p:sldIdLst><p:sldId id="1" r:id="rId2"/><p:sldId id="2" r:id="rId1"/><p:sldId id="3" r:id="rId3"/></p:sldIdLst></p:presentation>`,
      "ppt/_rels/presentation.xml.rels": relationships({
        rId1: "slides/slide1.xml",
        rId2: "/ppt/slides/slide2.xml",
        rId3: "slides/slide3.xml",
      }),
      "ppt/slides/slide1.xml": slide("made first"),
      "ppt/slides/slide2.xml": slide("shown first"),
      "ppt/slides/slide3.xml": `<p:sld/>`,
      "ppt/slides/_rels/slide1.xml.rels": relationships({ rId1: "../notesSlides/notesSlide1.xml" }),
      "ppt/notesSlides/notesSlide1.xml": `<p:notes><p:sp><p:ph type="sldNum"/><a:p><a:t>2</a:t></a:p></p:sp><p:sp><p:ph type="body" idx="1"/><a:p><a:t>speak slowly</a:t></a:p></p:sp></p:notes>`,
    })
    expect(await extract("powerpoint", file)).toBe(
      [
        "--- slide 1 of 3 ---",
        "shown first",
        "--- slide 2 of 3 ---",
        "made first",
        "Notes:",
        "speak slowly",
        "--- slide 3 of 3 ---",
        "[no text on this slide: probably a picture]",
      ].join("\n"),
    )
  })

  test("keeps spreadsheet values in their columns", async () => {
    const sheet = [
      // Styled empty cells and rows close themselves and must not take the next value.
      `<row r="2"><c r="A2" s="1"/><c r="B2" t="s"><v>2</v></c><c r="D2"><v>4.5</v></c></row>`,
      `<row r="3" ht="20"/>`,
      `<row r="5"><c r="A5" t="b"><v>1</v></c><c r="B5" t="inlineStr"><is><t>in line</t></is></c><c r="C5"><f>SUM(D2:D4)</f><v>4.5</v></c><c r="D5"><f>A1*2</f></c></row>`,
    ]
    const strings = `<sst><si><t>zero</t></si><si/><si><r><t>two </t></r><r><t>parts</t></r><rPh><t>phonetic</t></rPh></si></sst>`
    expect(await extract("excel", workbook(sheet.join(""), { "xl/sharedStrings.xml": strings }))).toBe(
      [
        '--- sheet "Data & more" (row number, then the cells from column A) ---',
        "2:  | two parts |  | 4.5",
        "5: TRUE | in line | 4.5 | =A1*2 (not calculated)",
      ].join("\n"),
    )
  })

  test("shows spreadsheet dates as dates and leaves other numbers alone", async () => {
    const styles = `<styleSheet><numFmts><numFmt numFmtId="164" formatCode="yyyy\\-mm\\-dd"/><numFmt numFmtId="165" formatCode="#,##0 &quot;days&quot;"/><numFmt numFmtId="166" formatCode="[h]:mm"/></numFmts><cellStyleXfs><xf numFmtId="14"/></cellStyleXfs><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/><xf numFmtId="165"/><xf numFmtId="166"/><xf numFmtId="20"/></cellXfs></styleSheet>`
    const cells = [
      [0, "46112"],
      [1, "46112"],
      [2, "46112.75"],
      [3, "46112"],
      [4, "1.25"],
      [5, "0.5"],
    ].map(([style, value]) => `<c s="${style}"><v>${value}</v></c>`)
    expect(
      (await extract("excel", workbook(`<row>${cells.join("")}</row>`, { "xl/styles.xml": styles }))).split("\n")[1],
    ).toBe("1: 46112 | 2026-03-31 | 2026-03-31 18:00:00 | 46112 | 1.25 | 12:00:00")
  })

  test("explains files it cannot read", async () => {
    const message = (bytes: Uint8Array) =>
      extract("word", bytes).then(
        () => "",
        (error: Error) => error.message,
      )
    expect(await message(new Uint8Array(100))).toContain("damaged or not an Office file")
    expect(await message(Uint8Array.from([0xd0, 0xcf, 0x11, 0xe0, ...new Uint8Array(100)]))).toContain(
      "password-protected",
    )
    expect(await message(zip({ "other.xml": "<a/>" }))).toContain("word/document.xml is missing")
  })
})
