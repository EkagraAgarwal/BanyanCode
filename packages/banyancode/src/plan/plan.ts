import type { Plan, Section, State, Todo } from "./rpc.js"

/** A plan is read by a person. Past this it is a specification, and every rewrite of it costs its full length. */
export const MAX_CHARS = 60_000

export interface SectionInput {
  readonly id: string
  readonly title?: string | undefined
  readonly html: string
  readonly step?: boolean | undefined
}

export interface WriteInput {
  readonly title: string
  readonly summary: string
  readonly sections: ReadonlyArray<SectionInput>
}

export interface EditInput {
  readonly title?: string | undefined
  readonly summary?: string | undefined
  readonly sections?: ReadonlyArray<SectionInput> | undefined
  readonly after?: string | undefined
  readonly remove?: ReadonlyArray<string> | undefined
  readonly note: string
}

export type Result = { readonly plan: Plan } | { readonly error: string }

export const EMPTY: State = { plan: null, todos: [] }

export const slug = (text: string) =>
  text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60)

/**
 * Removes what a plan never needs and a viewer must not run. The saved page also forbids scripts, and the desktop app
 * draws a fixed set of elements, so this only keeps junk out of the stored copy.
 */
export const clean = (html: string) =>
  html
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/<(script|style|iframe|object|template)\b[\s\S]*?<\/\1\s*>/gi, "")
    .replace(/<\/?(?:script|style|iframe|object|embed|template|meta|link|base|form|html|head|body)\b[^>]*>/gi, "")
    .trim()

export const write = (previous: Plan | null, input: WriteInput, now: number): Result => {
  const version = (previous?.version ?? 0) + 1
  const sections = input.sections.map((section) => normalize(section, previous?.sections, version))
  return checked({
    title: input.title.trim(),
    summary: clean(input.summary),
    sections,
    version,
    updatedAt: now,
    ...(previous?.approved === undefined ? {} : { approved: previous.approved }),
  })
}

export const edit = (previous: Plan | null, input: EditInput, now: number): Result => {
  if (previous === null) return { error: "There is no plan yet. Write one with plan_write first." }
  const known = previous.sections.map((section) => section.id)
  const unknown = [...(input.remove ?? []), ...(input.after === undefined ? [] : [input.after])]
    .map(slug)
    .filter((id) => !known.includes(id))
  if (unknown.length > 0)
    return { error: `The plan has no section ${unknown.join(", ")}. Its sections are ${known.join(", ")}.` }

  const version = previous.version + 1
  const changed = (input.sections ?? []).map((section) => normalize(section, previous.sections, version))
  const removed = new Set((input.remove ?? []).map(slug))
  const kept = previous.sections
    .filter((section) => !removed.has(section.id))
    .map((section) => changed.find((next) => next.id === section.id) ?? section)
  const added = changed.filter((section) => !known.includes(section.id))
  const at = input.after === undefined ? -1 : kept.findIndex((section) => section.id === slug(input.after ?? ""))
  const sections = at === -1 ? [...kept, ...added] : [...kept.slice(0, at + 1), ...added, ...kept.slice(at + 1)]
  return checked({
    ...previous,
    title: input.title?.trim() || previous.title,
    summary: input.summary === undefined ? previous.summary : clean(input.summary),
    sections,
    version,
    updatedAt: now,
    note: input.note.trim(),
  })
}

export const approve = (plan: Plan, version: number): Plan => ({ ...plan, approved: Math.min(version, plan.version) })

const normalize = (
  input: SectionInput,
  previous: ReadonlyArray<Section> | undefined,
  version: number,
): Section => {
  const id = slug(input.id)
  const before = previous?.find((section) => section.id === id)
  const next = {
    id,
    title: input.title?.trim() || before?.title || input.id.trim(),
    html: clean(input.html),
    step: input.step ?? before?.step ?? false,
  }
  // An untouched section keeps its version, so rewriting the whole plan does not mark all of it as changed.
  const same = before?.title === next.title && before.html === next.html && before.step === next.step
  return { ...next, version: same ? before.version : version }
}

const checked = (plan: Plan): Result => {
  if (plan.title === "") return { error: "The plan needs a title." }
  if (plan.sections.length === 0) return { error: "The plan needs at least one section." }
  const ids = plan.sections.map((section) => section.id)
  const twice = ids.find((id, index) => ids.indexOf(id) !== index)
  if (twice !== undefined) return { error: `Two sections have the id ${twice}. Give each its own.` }
  if (ids.includes("")) return { error: "Every section needs an id made of letters and digits." }
  const size = plan.sections.reduce((sum, section) => sum + section.html.length, plan.summary.length)
  if (size > MAX_CHARS)
    return { error: `The plan is ${size} characters long. Keep it under ${MAX_CHARS}: a person has to read it.` }
  return { plan }
}

export type Progress = "pending" | "in_progress" | "completed"

/** A step is done when all its to-do items are, and under way once one has started. */
export const progress = (id: string, todos: ReadonlyArray<Todo>): Progress | undefined => {
  const mine = todos.filter((todo) => todo.section === id && todo.status !== "cancelled")
  if (mine.length === 0) return undefined
  if (mine.every((todo) => todo.status === "completed")) return "completed"
  if (mine.some((todo) => todo.status !== "pending")) return "in_progress"
  return "pending"
}

/** The plan as the agent reads it back: every section with its id, so it can edit one. */
export const text = (state: State) => {
  if (state.plan === null) return "There is no plan yet."
  const sections = state.plan.sections.map((section) => {
    const status = section.step ? progress(section.id, state.todos) : undefined
    const attributes = [
      `id="${section.id}"`,
      ...(section.step ? ["step"] : []),
      ...(status === undefined ? [] : [`status="${status}"`]),
    ]
    return `<section ${attributes.join(" ")}>\n<h2>${section.title}</h2>\n${section.html}\n</section>`
  })
  return [`<h1>${state.plan.title}</h1>`, state.plan.summary, ...sections].join("\n\n")
}

export const describeTodos = (todos: ReadonlyArray<Todo>) => {
  if (todos.length === 0) return "To-do list cleared."
  const count = (status: Todo["status"]) => todos.filter((todo) => todo.status === status).length
  const rest = (["in_progress", "pending", "cancelled"] as const).flatMap((status) =>
    count(status) ? [`${count(status)} ${status.replace("_", " ")}`] : [],
  )
  return `To-do list updated: ${[`${count("completed")}/${todos.length} completed`, ...rest].join(", ")}.`
}

/**
 * What to add to a to-do update so the plan stays true. It goes in the tool result rather than the prompt, so the
 * agent is asked when something was just finished and the cached prefix does not move.
 */
export const nudge = (before: State, todos: ReadonlyArray<Todo>) => {
  const plan = before.plan
  if (plan === null) return undefined
  const ids = plan.sections.map((section) => section.id)
  const lost = [...new Set(todos.flatMap((todo) => (todo.section && !ids.includes(todo.section) ? [todo.section] : [])))]
  if (lost.length > 0) return `The plan has no section ${lost.join(", ")}. Its sections are ${ids.join(", ")}.`
  const open = todos.filter((todo) => todo.status === "pending" || todo.status === "in_progress")
  const done = (list: ReadonlyArray<Todo>) => list.filter((todo) => todo.status === "completed").length
  if (todos.length > 0 && open.length === 0)
    return "Everything on the list is done. Use plan_edit to make the plan match what you built and how you checked it."
  if (done(todos) > done(before.todos))
    return "If what you just learned changes a step, a decision or a risk in the plan, update that section with plan_edit."
  return undefined
}
