import { progress } from "./plan.js"
import type { State } from "./rpc.js"

/**
 * The plan as one page without scripts or outside requests, so it opens in any browser and can be sent to someone.
 * The class names are the ones `plan_write` tells the agent about.
 */
export const page = (state: State) => {
  if (state.plan === null) return undefined
  const plan = state.plan
  const steps = plan.sections.filter((section) => section.step)
  const status = (id: string) => progress(id, state.todos) ?? "pending"
  const outline = plan.sections.map((section) => {
    const mark = section.step ? `<i class="mark ${status(section.id)}"></i>` : `<i class="mark none"></i>`
    return `<li><a href="#${section.id}">${mark}<span>${escape(section.title)}</span></a></li>`
  })
  const todos = state.todos.map(
    (todo) => `<li class="${todo.status}"><i class="mark ${todo.status}"></i><span>${escape(todo.content)}</span></li>`,
  )
  const sections = plan.sections.map((section) => {
    const number = steps.indexOf(section) + 1
    const fresh =
      plan.approved !== undefined && section.version > plan.approved
        ? `<span class="tag">Changed since you approved it</span>`
        : ""
    return `<section id="${section.id}"><h2>${number > 0 ? `${number}. ` : ""}${escape(section.title)}${fresh}</h2>\n${section.html}\n</section>`
  })
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action 'none'; base-uri 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escape(plan.title)}</title>
<style>${CSS}</style>
</head>
<body>
<nav aria-label="Plan">
<ol>${outline.join("\n")}</ol>
${todos.length === 0 ? "" : `<h3>To-do ${state.todos.filter((todo) => todo.status === "completed").length} of ${todos.length}</h3>\n<ul>${todos.join("\n")}</ul>`}
</nav>
<main>
<h1>${escape(plan.title)}</h1>
<div class="summary">${plan.summary}</div>
${sections.join("\n")}
<footer>Version ${plan.version}, ${new Date(plan.updatedAt).toISOString().slice(0, 16).replace("T", " ")} UTC</footer>
</main>
</body>
</html>
`
}

const escape = (text: string) =>
  text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;")

const CSS = `
:root { color-scheme: light dark; --bg: light-dark(#fff, #181818); --raised: light-dark(#f7f7f5, #1f1f1f); --fill: light-dark(#ededeb, #2a2a2a); --line: light-dark(#e2e2df, #333); --text: light-dark(#1a1a1a, #ececec); --muted: light-dark(#5f5f5c, #a0a0a0); --accent: light-dark(#1f66d0, #7aa7ff); --good: light-dark(#23783b, #7fd08a); --warn: light-dark(#8a5a10, #e0ad55); --bad: light-dark(#b3332a, #f0857b); }
* { box-sizing: border-box; }
body { margin: 0 auto; max-width: 1120px; padding: 32px 24px 80px; display: grid; grid-template-columns: 240px minmax(0, 720px); gap: 48px; background: var(--bg); color: var(--text); font: 15px/1.6 system-ui, "Segoe UI", sans-serif; }
nav { position: sticky; top: 32px; align-self: start; max-height: calc(100vh - 64px); overflow: auto; font-size: 13px; }
nav ol, nav ul { list-style: none; margin: 0; padding: 0; } nav h3 { margin: 24px 0 8px; color: var(--muted); font-size: 12px; font-weight: 500; }
nav li, nav a { display: flex; gap: 8px; color: var(--muted); text-decoration: none; } nav li { padding: 4px 0; } nav a:hover { color: var(--text); } nav .cancelled span { text-decoration: line-through; }
.mark { flex: none; width: 12px; height: 12px; margin-top: 4px; border: 1px solid var(--muted); border-radius: 3px; } .mark.completed { background: var(--good); border-color: var(--good); } .mark.in_progress { border-color: var(--accent); background: var(--accent); box-shadow: inset 0 0 0 2px var(--bg); } .mark.none { border-color: transparent; }
h1 { margin: 0 0 8px; font-size: 26px; line-height: 1.25; } h2 { font-size: 18px; margin: 0 0 8px; } h3 { font-size: 15px; margin: 20px 0 6px; } h4 { font-size: 14px; margin: 0 0 4px; } p { margin: 0 0 12px; } a { color: var(--accent); }
.summary { color: var(--muted); } section { border-top: 1px solid var(--line); padding: 24px 0 12px; scroll-margin-top: 16px; } footer { color: var(--muted); font-size: 12px; }
.tag { margin-left: 8px; padding: 1px 6px; border: 1px solid var(--warn); border-radius: 4px; color: var(--warn); font-size: 12px; font-weight: 500; }
code { font: 13px Consolas, ui-monospace, monospace; background: var(--fill); padding: 1px 4px; border-radius: 3px; } pre { margin: 0 0 16px; padding: 12px; overflow: auto; border: 1px solid var(--line); border-radius: 4px; background: var(--raised); } pre code { padding: 0; background: none; }
table { width: 100%; border-collapse: collapse; margin: 0 0 16px; font-size: 14px; } th, td { padding: 8px 10px; border: 1px solid var(--line); text-align: left; vertical-align: top; } th { background: var(--raised); font-weight: 600; }
blockquote { margin: 0 0 16px; padding-left: 12px; border-left: 2px solid var(--line); color: var(--muted); } details { margin: 0 0 16px; padding: 8px 12px; border: 1px solid var(--line); border-radius: 4px; } summary { cursor: pointer; }
svg { display: block; max-width: 100%; height: auto; margin: 0 0 16px; color: var(--text); }
svg:not([fill]) { fill: currentColor; }
.cards { display: grid; grid-template-columns: repeat(auto-fit, minmax(190px, 1fr)); gap: 10px; margin: 0 0 16px; } .cards > * { padding: 12px; border: 1px solid var(--line); border-radius: 4px; background: var(--raised); } .cards > .pick { border-color: var(--accent); } .cards > * > :last-child { margin-bottom: 0; }
.flow { display: flex; flex-wrap: wrap; gap: 8px 0; margin: 0 0 16px; } .flow > * { padding: 8px 12px; border: 1px solid var(--line); border-radius: 4px; background: var(--raised); font-size: 14px; } .flow > * + * { margin-left: 28px; position: relative; } .flow > * + *::before { content: "\\2192"; position: absolute; left: -22px; color: var(--muted); } .flow small { display: block; color: var(--muted); }
.note, .risk, .good { margin: 0 0 16px; padding: 10px 12px; border: 1px solid var(--accent); border-radius: 4px; } .risk { border-color: var(--warn); } .good { border-color: var(--good); } .note > :last-child, .risk > :last-child, .good > :last-child { margin-bottom: 0; }
meter { width: 100%; height: 10px; }
@media (max-width: 860px) { body { display: block; } nav { position: static; max-height: none; margin-bottom: 32px; } }
`
