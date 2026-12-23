export * as LookNetwork from "./network.js"

import { randomBytes } from "node:crypto"
import { lookup } from "node:dns/promises"
import { readFile, realpath, stat } from "node:fs/promises"
import { createServer, request, type IncomingHttpHeaders, type IncomingMessage, type ServerResponse } from "node:http"
import { BlockList, connect, isIP, type Socket } from "node:net"
import { networkInterfaces } from "node:os"
import path from "node:path"
import type { Duplex } from "node:stream"

/**
 * Every connection of the headless browser goes through this loopback proxy, so
 * the network rules also hold for frames, workers, sockets and each redirect
 * hop, and the address that was checked is the address that is dialled. Local
 * files are served by the same proxy under an unguessable `.localhost` name.
 */

export interface Policy {
  /** `host:port` of an http(s) target, always reachable. */
  readonly origin?: string
  /** Allow hosts other than loopback and the target's own. */
  readonly network: boolean
  /** The target is a public site, which must not reach services on this machine. */
  readonly remote?: boolean
  /** Project directory (real path) served to the page. */
  readonly root?: string
  /** Addresses of a host name; the system resolver unless given. */
  readonly resolve?: (name: string) => Promise<string[]>
}

/** Every address that ends up on this machine: loopback, the wildcards and its own network addresses. */
const machineAddresses = () => {
  const list = new BlockList()
  list.addSubnet("127.0.0.0", 8, "ipv4")
  list.addAddress("0.0.0.0", "ipv4")
  list.addAddress("::1", "ipv6")
  list.addAddress("::", "ipv6")
  Object.values(networkInterfaces())
    .flatMap((addresses) => addresses ?? [])
    .forEach((item) => list.addAddress(item.address, item.family === "IPv4" ? "ipv4" : "ipv6"))
  return list
}

/** Cloud metadata and link-local addresses, refused whatever the policy says. */
const forbidden = new BlockList()
forbidden.addSubnet("169.254.0.0", 16, "ipv4")
forbidden.addSubnet("fe80::", 10, "ipv6")
forbidden.addAddress("fd00:ec2::254", "ipv6")
forbidden.addAddress("100.100.100.200", "ipv4")
forbidden.addAddress("168.63.129.16", "ipv4")

const TYPES: Readonly<Record<string, string>> = {
  ".html": "text/html; charset=utf-8",
  ".htm": "text/html; charset=utf-8",
  ".xhtml": "application/xhtml+xml",
  ".svg": "image/svg+xml",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json",
  ".wasm": "application/wasm",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
  ".avif": "image/avif",
  ".ico": "image/x-icon",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".otf": "font/otf",
  ".mp4": "video/mp4",
  ".webm": "video/webm",
  ".txt": "text/plain; charset=utf-8",
}

const bare = (hostname: string) => hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "")

export const isLoopback = (hostname: string) => {
  const name = bare(hostname)
  if (name === "localhost" || name.endsWith(".localhost") || name === "::1") return true
  return isIP(name) === 4 && name.startsWith("127.")
}

export const isForbidden = (address: string) => {
  const family = isIP(bare(address))
  return family !== 0 && forbidden.check(bare(address), family === 4 ? "ipv4" : "ipv6")
}

export const hostKey = (url: URL) =>
  `${bare(url.hostname)}:${url.port || (url.protocol === "https:" || url.protocol === "wss:" ? "443" : "80")}`

/** Dotfiles and environment files are never served, under any spelling Windows accepts. */
export const isHidden = (segment: string) =>
  segment.startsWith(".") || /\.env(\.|$)/i.test(segment) || /[\\/:\0]|[. ]$/.test(segment)

export const inside = (root: string, file: string) => {
  const relative = path.relative(root, file)
  return relative !== "" && relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative)
}

export const start = async (policy: Policy) => {
  const host = `look-${randomBytes(12).toString("hex")}.localhost`
  /** `host:port` → why it was refused. */
  const blocked = new Map<string, string>()
  /** Loopback ports the page must not reach: the debugger and this proxy. */
  const reserved = new Set<number>()
  const sockets = new Set<Duplex>()
  const machine = machineAddresses()
  const isMachine = (address: string) => machine.check(address, isIP(address) === 4 ? "ipv4" : "ipv6")
  const lookupName =
    policy.resolve ?? ((name: string) => lookup(name, { all: true }).then((found) => found.map((item) => item.address)))
  /** One answer per name for the whole call, so a name cannot point somewhere else once it was allowed. */
  const answers = new Map<string, Promise<string[]>>()
  const addressesOf = (name: string) => {
    const known = answers.get(name)
    if (known) return known
    const answer = lookupName(name).catch((): string[] => [])
    answers.set(name, answer)
    return answer
  }

  const track = <T extends Duplex>(socket: T) => {
    sockets.add(socket)
    socket.on("error", () => socket.destroy())
    socket.on("close", () => sockets.delete(socket))
    return socket
  }

  const resolve = async (url: URL): Promise<{ addresses: string[] } | { refused: string }> => {
    const name = bare(url.hostname)
    const port = Number(url.port || 80)
    const local = isLoopback(name)
    if (!local && !policy.network && hostKey(url) !== policy.origin)
      return { refused: "external host, not allowed without network: true" }
    const addresses = isIP(name)
      ? [name]
      : name === "localhost" || name.endsWith(".localhost")
        ? ["127.0.0.1", "::1"]
        : await addressesOf(name)
    if (addresses.some(isForbidden)) return { refused: "link-local or cloud metadata address, never allowed" }
    // Checked on the address, so a public name that points at 127.0.0.1 does not get through either. The target
    // itself may be this machine under another name, but then every address of it is.
    const own = hostKey(url) === policy.origin && addresses.every(isMachine)
    if (policy.remote && !own && addresses.some(isMachine))
      return { refused: "a public page may not reach this machine" }
    // By port alone: 0.0.0.0, mapped addresses and local interface addresses all reach loopback too.
    if (reserved.has(port)) return { refused: "port reserved by the browser session" }
    return { addresses }
  }

  /** First address that accepts a connection. */
  const dial = async (addresses: string[], port: number): Promise<Socket | undefined> => {
    if (addresses.length === 0) return undefined
    const socket = track(connect({ host: addresses[0], port }))
    const open = await new Promise<boolean>((done) => {
      socket.once("connect", () => done(true))
      socket.once("close", () => done(false))
      socket.setTimeout(5_000, () => socket.destroy())
    })
    if (!open) return dial(addresses.slice(1), port)
    socket.setTimeout(0)
    return socket
  }

  const refuse = (response: ServerResponse, status: number, reason: string) => {
    response.writeHead(status, { "content-type": "text/plain", "x-look-blocked": reason })
    response.end(reason)
  }

  const serve = async (url: URL, response: ServerResponse) => {
    const root = policy.root
    if (root === undefined) return refuse(response, 403, "no files are served")
    const segments = url.pathname.split("/").filter(Boolean).map(decodeURIComponent)
    if (segments.some(isHidden)) return refuse(response, 403, "dotfiles and env files are not served")
    const requested = path.join(root, ...segments)
    const found = await realpath((await stat(requested)).isDirectory() ? path.join(requested, "index.html") : requested)
    if (!inside(root, found) || path.relative(root, found).split(path.sep).some(isHidden))
      return refuse(response, 403, "outside the project or a dotfile")
    // Reading a named pipe or a device would never end.
    if (!(await stat(found)).isFile()) return refuse(response, 403, "not a regular file")
    const body = await readFile(found)
    response.writeHead(200, {
      "content-type": TYPES[path.extname(found).toLowerCase()] ?? "application/octet-stream",
      "content-length": body.length,
      "cache-control": "no-store",
    })
    response.end(body)
  }

  const forward = async (incoming: IncomingMessage, response: ServerResponse) => {
    const url = new URL(incoming.url ?? "")
    if (url.hostname === host) return serve(url, response)
    const resolved = await resolve(url)
    if ("refused" in resolved) {
      blocked.set(hostKey(url), resolved.refused)
      return refuse(response, 403, resolved.refused)
    }
    const socket = await dial(resolved.addresses, Number(url.port || 80))
    if (!socket) {
      response.writeHead(502)
      return response.end()
    }
    const address = socket.remoteAddress
    socket.destroy()
    const headers: IncomingHttpHeaders = { ...incoming.headers, host: url.host }
    delete headers["proxy-connection"]
    delete headers["proxy-authorization"]
    const upstream = request(
      { host: address, port: url.port || 80, method: incoming.method, path: url.pathname + url.search, headers },
      (result) => {
        response.writeHead(result.statusCode ?? 502, result.headers)
        result.pipe(response)
      },
    )
    upstream.on("error", () => response.destroy())
    response.on("close", () => upstream.destroy())
    incoming.pipe(upstream)
  }

  const tunnel = async (incoming: IncomingMessage, client: Duplex, head: Buffer) => {
    const url = new URL(`http://${incoming.url}`)
    const resolved = url.hostname === host ? { refused: "no tunnel to the file server" } : await resolve(url)
    if ("refused" in resolved) {
      blocked.set(`${bare(url.hostname)}:${url.port || 80}`, resolved.refused)
      return client.end("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }
    const upstream = await dial(resolved.addresses, Number(url.port || 80))
    if (!upstream) return client.end("HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    client.write("HTTP/1.1 200 Connection Established\r\n\r\n")
    upstream.write(head)
    upstream.pipe(client)
    client.pipe(upstream)
    client.on("close", () => upstream.destroy())
    upstream.on("close", () => client.destroy())
  }

  const server = createServer((incoming, response) => {
    forward(incoming, response).catch(() => {
      if (!response.headersSent) response.writeHead(404)
      response.end()
    })
  })
  server.on("connection", track)
  server.on("connect", (incoming, client, head) => {
    track(client)
    tunnel(incoming, client, head).catch(() => client.destroy())
  })
  await new Promise<void>((done, fail) => {
    server.once("error", fail)
    server.listen(0, "127.0.0.1", done)
  })
  const address = server.address()
  const port = typeof address === "object" && address !== null ? address.port : 0
  reserved.add(port)

  return {
    port,
    /** Origin under which the project directory is served. */
    files: `http://${host}`,
    blocked,
    reserve: (value: number) => reserved.add(value),
    close: () => {
      server.close()
      sockets.forEach((socket) => socket.destroy())
    },
  }
}

export type Proxy = Awaited<ReturnType<typeof start>>
