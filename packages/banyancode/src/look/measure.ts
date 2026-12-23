// The CLI type checks this file too, without the DOM library in its own config.
/// <reference lib="dom" />
/// <reference lib="dom.iterable" />

/**
 * Layout checks that run inside the page, in an isolated world so page scripts
 * cannot change what they see. `measure` is sent to the browser as source text:
 * it must not reference anything outside its own body.
 */

export type Kind =
  | "uncaught-error"
  | "blocked-request"
  | "failed-request"
  | "broken-image"
  | "page-overflow"
  | "text-clipped"
  | "outside-viewport"
  | "text-overlap"
  | "svg-text-outside"
  | "console-error"
  | "low-contrast"
  | "tiny-text"

export interface Problem {
  readonly kind: Kind
  readonly element?: string
  readonly text?: string
  readonly detail: string
  /** Larger is worse within one kind. */
  readonly size?: number
}

export interface Measurement {
  readonly pageWidth: number
  readonly pageHeight: number
  /** Page coordinates of the selected element. */
  readonly clip: { readonly x: number; readonly y: number; readonly width: number; readonly height: number }
  readonly problems: Problem[]
}

export const measure = async (selector: string | null): Promise<Measurement | null> => {
  const root = selector === null ? document.documentElement : document.querySelector(selector)
  if (!root) return null
  window.scrollTo(0, 0)
  const width = window.innerWidth
  const style = (element: Element, pseudo?: string) => getComputedStyle(element, pseudo)
  /** Rendered font size in CSS pixels below which text is reported. */
  const SMALLEST = 8
  const problems: Problem[] = []
  const seen = new Set<string>()

  const short = (element: Element) => {
    const tag = element.localName
    if (element.id) return `${tag}#${element.id}`
    const classes = [...element.classList].slice(0, 2).map((name) => `.${name}`)
    if (classes.length > 0) return tag + classes.join("")
    const siblings = [...(element.parentElement?.children ?? [])].filter((item) => item.localName === tag)
    return siblings.length > 1 ? `${tag}:nth-of-type(${siblings.indexOf(element) + 1})` : tag
  }
  const name = (element: Element) => {
    const parent = element.parentElement
    const own = short(element)
    if (/[#.]/.test(own) || !parent || parent === document.body || parent === document.documentElement) return own
    return `${short(parent)} > ${own}`
  }
  const snippet = (element: Element) => (element.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 40)
  const report = (kind: Problem["kind"], element: Element, detail: string, size: number, key = "") => {
    const id = `${kind}|${name(element)}|${snippet(element)}|${key}`
    if (seen.has(id)) return
    seen.add(id)
    problems.push({ kind, element: name(element), text: snippet(element) || undefined, detail, size })
  }
  const chain = (element: Element): Element[] =>
    element.parentElement ? [element, ...chain(element.parentElement)] : [element]

  /** Hidden on purpose: not rendered, transparent, or the screen-reader-only patterns. */
  const hidden = (element: Element) =>
    !element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) ||
    chain(element).some((item) => {
      const css = style(item)
      const tiny =
        /absolute|fixed/.test(css.position) &&
        item instanceof HTMLElement &&
        (item.offsetWidth <= 1 || item.offsetHeight <= 1)
      return tiny || css.clipPath.startsWith("inset(50%") || /^rect\((0|1)px/.test(css.clip)
    })

  /** Ancestors (and the element) whose overflow applies to it, following containing blocks. */
  const clippers = (element: Element) => {
    const found: Element[] = []
    let position = "static"
    for (const item of chain(element)) {
      if (item === document.body || item === document.documentElement) break
      const css = style(item)
      const skipped = position === "absolute" && css.position === "static" && css.transform === "none"
      if (skipped) continue
      if (css.overflowX !== "visible" || css.overflowY !== "visible") found.push(item)
      if (css.position === "fixed") break
      position = css.position
    }
    return found
  }

  const intersect = (rect: DOMRect, boxes: Element[]) =>
    boxes.reduce((current, box) => {
      const bounds = box.getBoundingClientRect()
      const css = style(box)
      const left = css.overflowX === "visible" ? current.left : Math.max(current.left, bounds.left)
      const right = css.overflowX === "visible" ? current.right : Math.min(current.right, bounds.right)
      const top = css.overflowY === "visible" ? current.top : Math.max(current.top, bounds.top)
      const bottom = css.overflowY === "visible" ? current.bottom : Math.min(current.bottom, bounds.bottom)
      return new DOMRect(left, top, Math.max(0, right - left), Math.max(0, bottom - top))
    }, rect)

  /** How many pixels of a text box are cut away for good, and by what. */
  const cut = (element: Element, rect: DOMRect) => {
    let scrollsX = false
    let scrollsY = false
    for (const box of clippers(element)) {
      const css = style(box)
      const bounds = box.getBoundingClientRect()
      const gone =
        rect.right <= bounds.left ||
        rect.left >= bounds.right ||
        rect.bottom <= bounds.top ||
        rect.top >= bounds.bottom
      // Carousel slides and collapsed panels sit entirely outside their box on purpose.
      if (gone) return undefined
      scrollsX = scrollsX || /auto|scroll/.test(css.overflowX)
      scrollsY = scrollsY || /auto|scroll/.test(css.overflowY)
      const ellipsis = css.textOverflow === "ellipsis" || style(element).textOverflow === "ellipsis"
      const clamp = !["", "none"].includes(css.getPropertyValue("-webkit-line-clamp"))
      const x =
        !scrollsX && !ellipsis && /hidden|clip/.test(css.overflowX)
          ? Math.max(rect.right - bounds.right, bounds.left - rect.left)
          : 0
      const y =
        !scrollsY && !clamp && /hidden|clip/.test(css.overflowY)
          ? Math.max(rect.bottom - bounds.bottom, bounds.top - rect.top)
          : 0
      // Glyph boxes are a little taller than tight line heights, so allow a quarter line vertically.
      if (x > 2 || y > Math.max(3, rect.height * 0.25)) return { box, x: Math.max(0, x), y: Math.max(0, y) }
    }
    return undefined
  }

  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
  const nodes: Text[] = []
  while (walker.nextNode() && nodes.length < 4_000) nodes.push(walker.currentNode as Text)
  const items = nodes.flatMap((node) => {
    const element = node.parentElement
    if (!element || !node.data.trim() || element.closest("script,style,noscript,template,title,select,textarea"))
      return []
    if (hidden(element)) return []
    const svg = element.closest("svg")
    const range = document.createRange()
    range.selectNodeContents(node)
    return [...range.getClientRects()]
      .slice(0, 8)
      .filter((rect) => rect.width > 2 && rect.height > 2)
      // Parked far above or left of the page: skip links and off-canvas menus.
      .filter((rect) => svg !== null || (rect.right > 0 && rect.bottom > 0))
      .map((rect) => ({ node, element, rect, svg }))
  })

  const pageWidth = document.documentElement.scrollWidth
  if (pageWidth > width + 2)
    problems.push({
      kind: "page-overflow",
      detail: `page is ${pageWidth}px wide in a ${width}px window and scrolls sideways`,
      size: pageWidth - width,
    })

  const scrolls = pageWidth > width + 2
  const offends = (element: Element) => {
    const rect = element.getBoundingClientRect()
    if (rect.width <= 1 || rect.height <= 1) return false
    if (rect.right > width + 2) return rect.left < width || scrolls
    return rect.left < -2 && rect.right > 0
  }
  const contained = (element: Element) => clippers(element).some((box) => box !== element)
  const culprits = [root, ...root.querySelectorAll("*")]
    .filter((element) => element !== document.documentElement && !element.parentElement?.closest("svg"))
    .filter((element) => offends(element) && !contained(element) && !hidden(element))
  const offending = new Set(culprits)
  const outermost = culprits.filter((element) => !chain(element).slice(1).some((item) => offending.has(item)))
  outermost.forEach((element) => {
    const rect = element.getBoundingClientRect()
    report(
      "outside-viewport",
      element,
      `spans x ${Math.round(rect.left)}..${Math.round(rect.right)} in a ${width}px window`,
      Math.max(rect.right - width, -rect.left),
    )
  })

  const canvasOf = (svg: SVGElement) => {
    // An inner svg that lets content overflow is not the canvas; the outer one is.
    if (svg !== (document.documentElement as Element) && style(svg).overflow === "visible") return undefined
    return svg.getBoundingClientRect()
  }
  items.forEach((item) => {
    const rect = item.rect
    if (item.svg) {
      const canvas = canvasOf(item.svg)
      if (!canvas) return
      const over = Math.max(
        canvas.left - rect.left,
        rect.right - canvas.right,
        canvas.top - rect.top,
        rect.bottom - canvas.bottom,
      )
      if (over > 2)
        report("svg-text-outside", item.element, `extends ${Math.round(over)}px outside the SVG canvas`, over)
      return
    }
    const lost = cut(item.element, rect)
    if (lost) {
      const amount = [
        lost.x > 0 ? `${Math.round(lost.x)}px horizontally` : "",
        lost.y > 0 ? `${Math.round(lost.y)}px vertically` : "",
      ].filter(Boolean)
      report("text-clipped", item.element, `cut off by ${name(lost.box)}: ${amount.join(", ")}`, lost.x + lost.y)
      return
    }
    const past = Math.max(rect.right - width, -rect.left)
    if (past <= 2 || contained(item.element) || chain(item.element).some((element) => offending.has(element)))
      return
    report("outside-viewport", item.element, `text extends ${Math.round(past)}px past the window`, past)
  })

  /** Runs `read` with the document point scrolled into the window. */
  const at = <T>(x: number, y: number, read: (x: number, y: number) => T) => {
    window.scrollTo(0, Math.max(0, y - window.innerHeight / 2))
    const result = read(x, y - window.scrollY)
    window.scrollTo(0, 0)
    return result
  }
  const paint = new OffscreenCanvas(1, 1).getContext("2d", { willReadFrequently: true })
  const rgba = (color: string) => {
    if (!paint) return [0, 0, 0, 0]
    paint.clearRect(0, 0, 1, 1)
    paint.fillStyle = color
    paint.fillRect(0, 0, 1, 1)
    const data = paint.getImageData(0, 0, 1, 1).data
    return [data[0], data[1], data[2], data[3] / 255]
  }

  /** Rotation and scale between an element's own units and the window. */
  const matrixOf = (element: Element) => {
    let matrix = new DOMMatrix()
    for (const item of chain(element)) {
      // Covers the viewBox and every transform further out.
      // Chromium returns the older SVGMatrix, which cannot be multiplied by a DOMMatrix.
      if (item instanceof SVGGraphicsElement)
        return DOMMatrix.fromMatrix(item.getScreenCTM() ?? undefined).multiply(matrix)
      const css = style(item)
      if (css.display === "inline") continue
      const own = [
        /^[-\d.]+deg$/.test(css.rotate) ? `rotate(${css.rotate})` : "",
        /^\d/.test(css.scale) ? `scale(${css.scale.split(" ").slice(0, 2).join(",")})` : "",
        css.transform === "none" ? "" : css.transform,
      ]
      matrix = new DOMMatrix(own.join(" ").trim() || undefined).multiply(matrix)
    }
    return matrix
  }

  /** The outline of a line of text and its two edge normals. The browser only gives the upright box around slanted text. */
  const outline = (element: Element, rect: DOMRect, visible: DOMRect) => {
    const { a, b, c, d } = matrixOf(element)
    const css = style(element)
    const upright = Math.min(Math.abs(a), Math.abs(b)) < 0.03 * Math.max(Math.abs(a), Math.abs(b))
    if (upright || !paint || css.writingMode !== "horizontal-tb")
      return {
        corners: [
          [visible.left, visible.top],
          [visible.right, visible.top],
          [visible.right, visible.bottom],
          [visible.left, visible.bottom],
        ],
        across: [0, 1],
        along: [1, 0],
        height: visible.height,
      }
    paint.font = `${css.fontStyle} ${css.fontWeight} ${css.fontSize} ${css.fontFamily}`
    const font = paint.measureText("x")
    const height = font.fontBoundingBoxAscent + font.fontBoundingBoxDescent
    const length = Math.max(
      0,
      Math.abs(a) >= Math.abs(b)
        ? (rect.width - Math.abs(c) * height) / Math.abs(a)
        : (rect.height - Math.abs(d) * height) / Math.abs(b),
    )
    const x = rect.left + rect.width / 2
    const y = rect.top + rect.height / 2
    const run = Math.hypot(a, b)
    const rise = Math.hypot(c, d)
    return {
      corners: [
        [-1, -1],
        [1, -1],
        [1, 1],
        [-1, 1],
      ].map(([i, j]) => [
        x + (i * a * length + j * c * height) / 2,
        y + (i * b * length + j * d * height) / 2,
      ]),
      across: [-b / run, a / run],
      along: [d / rise, -c / rise],
      height: (Math.abs(a * d - b * c) / run) * height,
    }
  }
  type Outline = ReturnType<typeof outline>
  /** How deep two outlines reach into each other along an axis; negative when there is a gap. */
  const depth = (a: Outline, b: Outline, axis: number[]) => {
    const spans = [a, b].map((item) => item.corners.map(([x, y]) => x * axis[0] + y * axis[1]))
    return Math.min(...spans.map((span) => Math.max(...span))) - Math.max(...spans.map((span) => Math.min(...span)))
  }

  const shown = items
    .map((item) => ({ ...item, visible: intersect(item.rect, item.svg ? [] : clippers(item.element)) }))
    .filter((item) => item.visible.width > 2 && item.visible.height > 2)
    .map((item) => ({ ...item, outline: outline(item.element, item.rect, item.visible) }))
  const pinned = (element: Element) => chain(element).some((item) => /fixed|sticky/.test(style(item).position))
  const opaqueBelow = (element: Element, other: Element) =>
    chain(element)
      .filter((item) => !item.contains(other))
      .some((item) => rgba(style(item).backgroundColor)[3] > 0.9 || style(item).backgroundImage !== "none")
  shown.slice(0, 1_500).forEach((a, index) => {
    shown.slice(index + 1, 1_500).forEach((b) => {
      if (a.node === b.node || a.element.contains(b.element) || b.element.contains(a.element)) return
      const x = Math.min(a.visible.right, b.visible.right) - Math.max(a.visible.left, b.visible.left)
      const y = Math.min(a.visible.bottom, b.visible.bottom) - Math.max(a.visible.top, b.visible.top)
      if (x <= 3 || y <= 0) return
      const wide = Math.min(...[a, b].map((item) => depth(a.outline, b.outline, item.outline.along)))
      const deep = Math.min(...[a, b].map((item) => depth(a.outline, b.outline, item.outline.across)))
      if (wide <= 3 || deep <= Math.min(a.outline.height, b.outline.height) * 0.35) return
      if (pinned(a.element) || pinned(b.element)) return
      const top = at(
        Math.max(a.visible.left, b.visible.left) + x / 2,
        Math.max(a.visible.top, b.visible.top) + y / 2,
        (px, py) => document.elementFromPoint(px, py),
      )
      if (!a.svg && !b.svg && top) {
        const upper = a.element.contains(top) ? a : b.element.contains(top) ? b : undefined
        // Something else, or an opaque box, hides the lower text: that is layering, not a collision.
        if (!upper && !top.contains(a.element) && !top.contains(b.element)) return
        if (upper && opaqueBelow(upper.element, upper === a ? b.element : a.element)) return
      }
      report(
        "text-overlap",
        a.element,
        `overlaps ${name(b.element)} "${snippet(b.element)}" by ${Math.round(wide)}x${Math.round(deep)}px`,
        wide * deep,
        name(b.element) + snippet(b.element),
      )
    })
  })

  const scheme = style(document.documentElement).colorScheme
  const dark = scheme.includes("dark") && (matchMedia("(prefers-color-scheme: dark)").matches || scheme === "dark")
  const luminance = (color: number[]) =>
    color.slice(0, 3).reduce((sum, value, index) => {
      const channel = value / 255
      const linear = channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4
      return sum + linear * [0.2126, 0.7152, 0.0722][index]
    }, 0)
  const over = (front: number[], back: number[]) => [
    ...[0, 1, 2].map((index) => front[index] * front[3] + back[index] * (1 - front[3])),
    1,
  ]

  /** The colour behind a piece of text, or undefined when it cannot be known (image, gradient, overlay). */
  const background = (element: Element, rect: DOMRect, svg: boolean) => {
    const stack = at(rect.left + rect.width / 2, rect.top + rect.height / 2, (x, y) => document.elementsFromPoint(x, y))
    const from = stack.findIndex((item) => element.contains(item) || item.contains(element))
    if (stack.slice(0, Math.max(0, from)).some((item) => !item.contains(element))) return undefined
    const below = from < 0 ? chain(element) : stack.slice(from)
    const layers = [...new Set([...below, document.body, document.documentElement])].filter(Boolean)
    const colors: number[][] = []
    for (const layer of layers) {
      const css = style(layer)
      const shape = layer instanceof SVGGeometryElement
      if (layer !== element && !layer.contains(element)) {
        if (layer.matches("img,video,canvas,iframe,picture,image") || (!svg && shape)) return undefined
      }
      if (css.backgroundImage !== "none") return undefined
      const overlay = ["::before", "::after"].some((pseudo) => {
        const extra = style(layer, pseudo)
        return (
          extra.content !== "none" && (extra.backgroundImage !== "none" || rgba(extra.backgroundColor)[3] > 0)
        )
      })
      if (overlay) return undefined
      if (shape && css.fill.startsWith("url(")) return undefined
      const color = shape
        ? rgba(css.fill === "none" ? "transparent" : css.fill).map((value, index) =>
            index === 3 ? value * Number(css.fillOpacity) : value,
          )
        : rgba(css.backgroundColor)
      // A positioned box's own ancestors are not necessarily behind it unless hit testing said so.
      if (color[3] > 0) colors.push(color)
      if (color[3] >= 0.99) break
    }
    return colors.reduceRight((back, front) => over(front, back), dark ? [18, 18, 18, 1] : [255, 255, 255, 1])
  }

  const checked = new Set<Element>()
  shown.slice(0, 600).forEach((item) => {
    if (checked.has(item.element) || item.element.closest(":disabled,[aria-disabled=true]")) return
    checked.add(item.element)
    const css = style(item.element)
    const fill = item.svg ? css.fill : css.getPropertyValue("-webkit-text-fill-color") || css.color
    if (fill === "none" || fill.startsWith("url(") || css.textShadow !== "none") return
    const effects = chain(item.element).some((element) => {
      const own = style(element)
      return (
        Number(own.opacity) < 1 ||
        own.filter !== "none" ||
        own.mixBlendMode !== "normal" ||
        own.backgroundClip === "text"
      )
    })
    if (effects) return
    const back = background(item.element, item.visible, item.svg !== null)
    if (!back) return
    const raw = rgba(fill)
    // Fully transparent text is hidden on purpose.
    if (raw[3] === 0) return
    const front = over(raw, back)
    const [light, shade] = [luminance(front), luminance(back)].sort((a, b) => b - a)
    const ratio = (light + 0.05) / (shade + 0.05)
    const size = parseFloat(css.fontSize)
    const required = size >= 24 || (size >= 18.66 && Number(css.fontWeight) >= 700) ? 3 : 4.5
    if (ratio >= required - 0.005) return
    const hex = (color: number[]) =>
      "#" + color.slice(0, 3).map((value) => Math.round(value).toString(16).padStart(2, "0")).join("")
    report(
      "low-contrast",
      item.element,
      `contrast ${ratio.toFixed(2)}:1, needs ${required}:1 (${hex(front)} on ${hex(back)})`,
      required - ratio,
    )
  })

  // A chart or a scaled-down box shrinks its text with it. One report per picture, or one for the rest of the page.
  const tiny = new Map<Element, Map<Element, number>>()
  shown.forEach((item) => {
    if (!/[\p{L}\p{N}]/u.test(item.node.data) || item.element.closest("[aria-hidden=true]")) return
    const { a, b, c, d } = matrixOf(item.element)
    const size = parseFloat(style(item.element).fontSize) * Math.sqrt(Math.abs(a * d - b * c))
    if (size >= SMALLEST) return
    const group = item.svg ?? root
    tiny.set(group, (tiny.get(group) ?? new Map<Element, number>()).set(item.element, size))
  })
  tiny.forEach((sizes, group) => {
    const [element, size] = [...sizes].reduce((least, item) => (item[1] < least[1] ? item : least))
    const others = sizes.size > 1 ? `; ${sizes.size} texts in ${short(group)} are under ${SMALLEST}px` : ""
    report("tiny-text", element, `shown at ${size.toFixed(1)}px, hard to read${others}`, SMALLEST - size)
  })

  await Promise.all(
    [...root.querySelectorAll("img"), ...(root instanceof HTMLImageElement ? [root] : [])]
      .filter((image) => image.getAttribute("src") && image.complete && image.naturalWidth === 0)
      .filter((image) => image.checkVisibility())
      .map((image) =>
        image.decode().then(
          () => {},
          () => report("broken-image", image, `failed to load: ${image.getAttribute("src")?.slice(0, 120)}`, 1),
        ),
      ),
  )

  const bounds = root.getBoundingClientRect()
  const whole = selector === null
  return {
    pageWidth,
    pageHeight: Math.max(document.documentElement.scrollHeight, window.innerHeight),
    clip: {
      x: whole ? 0 : Math.max(0, bounds.left + window.scrollX),
      y: whole ? 0 : Math.max(0, bounds.top + window.scrollY),
      width: whole ? width : bounds.width,
      height: whole ? document.documentElement.scrollHeight : bounds.height,
    },
    problems: problems.slice(0, 300),
  }
}
