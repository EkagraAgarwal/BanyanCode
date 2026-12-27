import path from "node:path"
import { setImmediate } from "node:timers/promises"
import { readXmlParts } from "./zip.js"

export type Kind = "pdf" | "word" | "powerpoint" | "excel"

const kinds: Record<string, Kind | undefined> = {
  ".pdf": "pdf",
  ".docx": "word",
  ".docm": "word",
  ".pptx": "powerpoint",
  ".pptm": "powerpoint",
  ".xlsx": "excel",
  ".xlsm": "excel",
}

export const kindOf = (file: string) => kinds[path.extname(file).toLowerCase()]

export async function extract(kind: Kind, bytes: Uint8Array): Promise<string> {
  if (kind === "pdf") return pdf(bytes)
  const parts = readXmlParts(bytes)
  if (kind === "word") return word(parts)
  if (kind === "powerpoint") return powerpoint(parts)
  return excel(parts)
}

async function pdf(bytes: Uint8Array) {
  const { getDocumentProxy } = await import("unpdf")
  // pdf.js takes ownership of the buffer, so hand it a copy.
  const document = await getDocumentProxy(bytes.slice()).catch((cause: unknown) => {
    if (cause instanceof Error && cause.name === "PasswordException") throw new Error("it is password-protected")
    throw cause
  })
  const pages: string[] = []
  for (let number = 1; number <= document.numPages; number++) {
    const page = await document.getPage(number)
    const content = await page.getTextContent()
    const text = content.items
      .map((item) => ("str" in item ? item.str + (item.hasEOL ? "\n" : "") : ""))
      .join("")
      .replace(/[ \t]+$/gm, "")
      .trim()
    page.cleanup()
    await setImmediate()
    pages.push(
      `--- page ${number} of ${document.numPages} ---`,
      text || "[no text on this page: probably a scan or a picture]",
    )
  }
  await document.loadingTask.destroy()
  return pages.join("\n")
}

async function word(parts: Map<string, string>) {
  const lines = await paragraphs(required(parts, "word/document.xml"))
  return lines.join("\n").replace(/\n{3,}/g, "\n\n").trim()
}

async function powerpoint(parts: Map<string, string>) {
  const root = "ppt/presentation.xml"
  const targets = await relationships(parts, root)
  // The presentation lists its slides in the order they are shown; file names do not.
  const slides: string[] = []
  await walk(required(parts, root), {
    open: (name, attributes) => {
      const slide = name === "sldId" ? targets.get(attribute(attributes, "r:id") ?? "") : undefined
      if (slide) slides.push(slide)
    },
  })
  const out: string[] = []
  for (const [index, slide] of slides.entries()) {
    const text = (await paragraphs(parts.get(slide) ?? "")).filter(Boolean)
    out.push(`--- slide ${index + 1} of ${slides.length} ---`)
    out.push(...(text.length > 0 ? text : ["[no text on this slide: probably a picture]"]))
    const notes = [...(await relationships(parts, slide)).values()].find((target) => target.includes("/notesSlides/"))
    // Besides the notes themselves, a notes page repeats the slide number.
    const body = (parts.get(notes ?? "") ?? "").split("</p:sp>").filter((shape) => /<p:ph\b[^>]*"body"/.test(shape))
    const spoken = (await paragraphs(body.join(""))).filter(Boolean)
    if (spoken.length > 0) out.push("Notes:", ...spoken)
  }
  return out.join("\n")
}

/**
 * The paragraphs of a Word document or a slide, one line each. A table row is one line with its
 * cells separated by ` | `.
 */
async function paragraphs(xml: string) {
  const body: string[] = []
  // Tables nest, so paragraphs go to the innermost open cell.
  const cells = [body]
  const rows: string[][] = []
  const open: { text: string; prefix: string }[] = []
  let hidden = 0
  let reading = false
  await walk(xml, {
    open: (name, attributes) => {
      // Tab stops are settings, and a fallback repeats a text box for old versions of Office.
      if (name === "tabs" || name === "tabLst" || name === "Fallback") hidden++
      if (hidden > 0) return
      if (name === "tr") rows.push([])
      if (name === "tc") cells.push([])
      if (name === "p") open.push({ text: "", prefix: "" })
      const paragraph = open.at(-1)
      if (!paragraph) return
      if (name === "t") reading = true
      if (name === "tab") paragraph.text += "\t"
      if (name === "br" || name === "cr") paragraph.text += "\n"
      if (name === "numPr") paragraph.prefix ||= "- "
      if (name === "pStyle") {
        const style = attribute(attributes, "w:val") ?? ""
        const level = style === "Title" ? 1 : Number(style.match(/^heading ?([1-6])$/i)?.[1] ?? 0)
        if (level > 0) paragraph.prefix = "#".repeat(level) + " "
        if (/^List ?(Bullet|Number)/i.test(style)) paragraph.prefix = "- "
      }
    },
    text: (value) => {
      const paragraph = open.at(-1)
      if (reading && paragraph) paragraph.text += value
    },
    close: (name) => {
      if (name === "tabs" || name === "tabLst" || name === "Fallback") {
        hidden--
        return
      }
      if (hidden > 0) return
      if (name === "t") reading = false
      if (name === "p") {
        const paragraph = open.pop()
        if (paragraph) cells.at(-1)?.push(paragraph.text.trim() ? paragraph.prefix + paragraph.text.trimEnd() : "")
      }
      if (name === "tc" && cells.length > 1) {
        const cell = cells.pop() ?? []
        rows.at(-1)?.push(cell.filter(Boolean).join(" ").replace(/\s*\n\s*/g, " "))
      }
      if (name === "tr") cells.at(-1)?.push((rows.pop() ?? []).join(" | "))
    },
  })
  return body.flatMap((line) => line.split("\n"))
}

async function excel(parts: Map<string, string>) {
  const root = "xl/workbook.xml"
  const targets = await relationships(parts, root)
  const strings = await sharedStrings(parts.get("xl/sharedStrings.xml") ?? "")
  const dateStyles = await findDateStyles(parts.get("xl/styles.xml") ?? "")
  const sheets: { name: string; xml: string }[] = []
  let epoch = 25_569
  await walk(required(parts, root), {
    open: (name, attributes) => {
      // Files from old Macs count days from 1904 instead of 1900.
      if (name === "workbookPr" && /date1904="(1|true)"/.test(attributes)) epoch -= 1_462
      if (name !== "sheet") return
      const xml = parts.get(targets.get(attribute(attributes, "r:id") ?? "") ?? "")
      if (xml !== undefined) sheets.push({ name: attribute(attributes, "name") ?? "", xml })
    },
  })
  const out: string[] = []
  for (const sheet of sheets) {
    out.push(`--- sheet "${sheet.name}" (row number, then the cells from column A) ---`)
    let row: string[] = []
    let rowNumber = 0
    let column = 0
    let cell = { type: "", date: false, value: "", formula: "" }
    let reading: "value" | "formula" | undefined
    await walk(sheet.xml, {
      open: (name, attributes) => {
        if (name === "row") {
          row = []
          column = 0
          rowNumber = Number(attribute(attributes, "r") ?? rowNumber + 1)
        }
        if (name === "c") {
          column = columnOf(attribute(attributes, "r")) ?? column + 1
          cell = {
            type: attribute(attributes, "t") ?? "n",
            date: dateStyles.has(Number(attribute(attributes, "s") ?? -1)),
            value: "",
            formula: "",
          }
        }
        if (name === "v" || name === "t") reading = "value"
        if (name === "f") reading = "formula"
      },
      text: (value) => {
        if (reading) cell[reading] += value
      },
      close: (name) => {
        if (name === "v" || name === "t" || name === "f") reading = undefined
        // Files written by scripts have formulas without results until Excel opens them.
        if (name === "c" && (cell.value || cell.formula)) {
          while (row.length < column - 1) row.push("")
          row[column - 1] = cell.value
            ? display(cell, strings, epoch).replace(/\s*\n\s*/g, " ")
            : `=${cell.formula} (not calculated)`
        }
        if (name === "row" && row.length > 0) out.push(`${rowNumber}: ${row.join(" | ")}`)
      },
    })
  }
  return out.join("\n")
}

function display(cell: { type: string; date: boolean; value: string }, strings: string[], epoch: number) {
  if (cell.type === "s") return strings[Number(cell.value)] ?? ""
  if (cell.type === "b") return cell.value === "1" ? "TRUE" : "FALSE"
  const days = Number(cell.value)
  if (cell.type !== "n" || !cell.date || !Number.isFinite(days) || days < 0 || days > 2_958_465) return cell.value
  const iso = new Date(Math.round((days - epoch) * 86_400) * 1_000).toISOString()
  if (days < 1) return iso.slice(11, 19)
  return Number.isInteger(days) ? iso.slice(0, 10) : iso.slice(0, 19).replace("T", " ")
}

async function sharedStrings(xml: string) {
  const strings: string[] = []
  let current = ""
  let reading = false
  let phonetic = false
  await walk(xml, {
    open: (name) => {
      if (name === "si") current = ""
      if (name === "rPh") phonetic = true
      if (name === "t") reading = !phonetic
    },
    text: (value) => {
      if (reading) current += value
    },
    close: (name) => {
      if (name === "t") reading = false
      if (name === "rPh") phonetic = false
      if (name === "si") strings.push(current)
    },
  })
  return strings
}

// Excel stores a date as a day count, and only the cell's number format tells it from a number.
async function findDateStyles(xml: string) {
  const formats = new Map<number, string>()
  const styles = new Set<number>()
  let inCells = false
  let index = 0
  await walk(xml, {
    open: (name, attributes) => {
      if (name === "numFmt")
        formats.set(Number(attribute(attributes, "numFmtId")), attribute(attributes, "formatCode") ?? "")
      if (name === "cellXfs") inCells = true
      if (name !== "xf" || !inCells) return
      const id = Number(attribute(attributes, "numFmtId") ?? 0)
      const code = formats.get(id)
      // `[h]:mm` is a duration. Quoted, escaped and other bracketed parts are plain text or colors.
      const custom =
        code !== undefined && !/\[[hms]+\]/i.test(code) && /[ymdhs]/i.test(code.replace(/"[^"]*"|\\.|\[[^\]]*\]/g, ""))
      if (custom || (code === undefined && ((id >= 14 && id <= 22) || id === 45 || id === 47))) styles.add(index)
      index++
    },
    close: (name) => {
      if (name === "cellXfs") inCells = false
    },
  })
  return styles
}

function columnOf(reference: string | undefined) {
  const letters = reference?.match(/^[A-Z]+/)?.[0]
  if (!letters) return
  return [...letters].reduce((column, letter) => column * 26 + letter.charCodeAt(0) - 64, 0)
}

async function relationships(parts: Map<string, string>, file: string) {
  const folder = path.posix.dirname(file)
  const targets = new Map<string, string>()
  await walk(parts.get(`${folder}/_rels/${path.posix.basename(file)}.rels`) ?? "", {
    open: (name, attributes) => {
      const id = attribute(attributes, "Id")
      const target = attribute(attributes, "Target")
      if (name !== "Relationship" || !id || !target) return
      targets.set(id, target.startsWith("/") ? target.slice(1) : path.posix.join(folder, target))
    },
  })
  return targets
}

function required(parts: Map<string, string>, name: string) {
  const xml = parts.get(name)
  if (xml === undefined) throw new Error(`the file is damaged or has another format (${name} is missing)`)
  return xml
}

const TAG = /<(\/?)(?:[\w.-]+:)?([\w.-]+)([^>]*?)(\/?)>|([^<]+)/g
const TOKENS_PER_TURN = 20_000

/**
 * Reports the tags and text of an XML part in one pass, by local name. It pauses regularly, because
 * a large sheet takes seconds and the service runs every session.
 */
async function walk(
  xml: string,
  on: {
    open?: (name: string, attributes: string) => void
    text?: (value: string) => void
    close?: (name: string) => void
  },
) {
  let tokens = 0
  for (const [, closing, name, attributes, empty, text] of xml.matchAll(TAG)) {
    if (++tokens % TOKENS_PER_TURN === 0) await setImmediate()
    if (text !== undefined) on.text?.(decode(text))
    if (name === undefined) continue
    if (!closing) on.open?.(name, attributes ?? "")
    if (closing || empty) on.close?.(name)
  }
}

function attribute(attributes: string, name: string) {
  const match = attributes.match(new RegExp(`\\s${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`))
  return match ? decode(match[1] ?? match[2] ?? "") : undefined
}

const ENTITIES: Record<string, string | undefined> = { lt: "<", gt: ">", quot: '"', apos: "'", amp: "&" }

function decode(value: string) {
  if (!value.includes("&")) return value
  return value.replace(/&(?:#x([0-9a-f]{1,6})|#(\d{1,7})|(\w+));/gi, (whole, hex, decimal, name) => {
    if (name) return ENTITIES[name] ?? whole
    const code = hex ? parseInt(hex, 16) : Number(decimal)
    return code <= 0x10ffff ? String.fromCodePoint(code) : whole
  })
}
