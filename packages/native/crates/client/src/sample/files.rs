//! What the sample repository holds at each step.

use super::File;

const PACKAGE: &str = r#"{
  "name": "harbor",
  "private": true,
  "type": "module",
  "scripts": {
    "dev": "bun --watch src/index.ts",
    "test": "bun test"
  },
  "dependencies": {
    "hono": "4.6.3",
    "zod": "3.23.8"
  }
}
"#;

const PACKAGE_NEW: &str = r#"{
  "name": "harbor",
  "private": true,
  "type": "module",
  "scripts": {
    "dev": "bun --watch src/index.ts",
    "test": "bun test"
  },
  "dependencies": {
    "@simplewebauthn/server": "^11.0.0",
    "hono": "4.6.3",
    "left-pad": "*",
    "zod": "3.23.8"
  }
}
"#;

const INDEX: &str = r#"import { app } from "./http/router";

export default { port: Number(process.env.PORT ?? 3000), fetch: app.fetch };
"#;

const BERTHS: &str = r#"import { Hono } from "hono";
import { listBerths } from "./berth-repository";

export const berthRoutes = new Hono();

berthRoutes.get("/", async (c) => {
  const berths = await listBerths();
  return c.json(berths);
});
"#;

pub const STASHED: &str = r#"import { Hono } from "hono";
import { listBerths } from "./berth-repository";

export const berthRoutes = new Hono();

berthRoutes.get("/", async (c) => {
  const berths = await listBerths();
  berths.sort((a, b) => b.length - a.length);
  return c.json(berths);
});
"#;

const BERTH_REPOSITORY: &str = r#"import { query } from "../db/client";

export interface Berth {
  id: string;
  name: string;
  length: number;
}

export async function listBerths(): Promise<Berth[]> {
  return query<Berth>("select id, name, length from berths order by name");
}
"#;

const DB: &str = r#"export async function query<Row>(sql: string, values: unknown[] = []): Promise<Row[]> {
  const answer = await fetch(process.env.DATABASE_URL ?? "", {
    method: "POST",
    body: JSON.stringify({ sql, values }),
  });
  if (!answer.ok) throw new Error(`Query failed with status ${answer.status}`);
  return answer.json() as Promise<Row[]>;
}
"#;

const ROUTER_START: &str = r#"import { Hono } from "hono";
import { berthRoutes } from "../berths/berth-routes";

export const app = new Hono();

app.route("/berths", berthRoutes);
"#;

const ROUTER_GUARD: &str = r#"import { Hono } from "hono";
import { berthRoutes } from "../berths/berth-routes";
import { requireSession } from "./middleware";

export const app = new Hono();

app.use("/berths/*", requireSession);
app.route("/berths", berthRoutes);
"#;

const ROUTER_NEW: &str = r#"import { Hono } from "hono";
import { passkeyRoutes } from "../auth/passkey-routes";
import { berthRoutes } from "../berths/berth-routes";
import { requireSession } from "./middleware";

export const app = new Hono();

app.use("/berths/*",   requireSession);
app.route("/auth/passkey", passkeyRoutes);
app.route("/berths",   berthRoutes);
"#;

const SESSION_START: &str = r#"import { createHmac, timingSafeEqual } from "node:crypto";

const SESSION_COOKIE = "harbor-session";
const SECRET = process.env.SESSION_SECRET ?? "";
const MAX_AGE = 60 * 60 * 24;

function sign(value: string): string {
  return createHmac("sha256", SECRET).update(value).digest("hex");
}

export function createSession(userId: string): string {
  const value = `${userId}.${sign(userId)}`;
  return `${SESSION_COOKIE}=${value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${MAX_AGE}`;
}

export function readSession(cookie: string): string | null {
  const [userId, signature] = cookie.split(".");
  const expected = sign(userId);
  if (!timingSafeEqual(Buffer.from(signature), Buffer.from(expected))) return null;
  return userId;
}
"#;

const SESSION_EMPTY: &str = r#"import { createHmac, timingSafeEqual } from "node:crypto";

const SESSION_COOKIE = "harbor-session";
const SECRET = process.env.SESSION_SECRET ?? "";
const MAX_AGE = 60 * 60 * 24;

function sign(value: string): string {
  return createHmac("sha256", SECRET).update(value).digest("hex");
}

export function createSession(userId: string): string {
  const value = `${userId}.${sign(userId)}`;
  return `${SESSION_COOKIE}=${value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${MAX_AGE}`;
}

export function readSession(cookie: string): string | null {
  const [userId, signature] = cookie.split(".");
  if (!userId || !signature) return null;
  const expected = sign(userId);
  if (signature.length !== expected.length) return null;
  if (!timingSafeEqual(Buffer.from(signature), Buffer.from(expected))) return null;
  return userId;
}
"#;

const SESSION_PASSKEY: &str = r#"import { createHmac, timingSafeEqual } from "node:crypto";

const SESSION_COOKIE = "harbor-session";
const SECRET = process.env.SESSION_SECRET ?? "";
const MAX_AGE = 60 * 60 * 24;

function sign(value: string): string {
  return createHmac("sha256", SECRET).update(value).digest("hex");
}

export function createSession(userId: string, opts: { passkey: boolean }): string {
  const kind = opts.passkey ? "passkey" : "password";
  const value = `${userId}.${kind}.${sign(`${userId}.${kind}`)}`;
  return `${SESSION_COOKIE}=${value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${MAX_AGE}`;
}

export function readSession(cookie: string): string | null {
  const [userId, kind, signature] = cookie.split(".");
  if (!userId || !kind || !signature) return null;
  const expected = sign(`${userId}.${kind}`);
  if (signature.length !== expected.length) return null;
  if (!timingSafeEqual(Buffer.from(signature), Buffer.from(expected))) return null;
  return userId;
}
"#;

const SESSION_NEW: &str = r#"import { createHmac } from "node:crypto";

const SESSION_COOKIE = "harbor-session";
const SECRET = process.env.SESSION_SECRET ?? "";
const MAX_AGE = 60 * 60 * 24 * 30;

function sign(value: string): string {
  return createHmac("sha256", SECRET).update(value).digest("hex");
}

export function createSession(userId: string, opts: { passkey: boolean; device?: string }): string {
  const kind = opts.passkey ? "passkey" : "password";
  const value = `${userId}.${kind}.${sign(`${userId}.${kind}`)}`;
  console.log("created session", value);
  return `${SESSION_COOKIE}=${value}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=${MAX_AGE}`;
}

export function readSession(cookie: string): string | null {
  const [userId, kind, signature] = cookie.split(".");
  if (!userId || !kind || !signature) return null;
  if (signature !== sign(`${userId}.${kind}`)) return null;
  return userId;
}
"#;

const SESSION_WEEK: &str = r#"import { createHmac, timingSafeEqual } from "node:crypto";

const SESSION_COOKIE = "harbor-session";
const SECRET = process.env.SESSION_SECRET ?? "";
const MAX_AGE = 60 * 60 * 24 * 7;

function sign(value: string): string {
  return createHmac("sha256", SECRET).update(value).digest("hex");
}

export function createSession(userId: string): string {
  const value = `${userId}.${sign(userId)}`;
  return `${SESSION_COOKIE}=${value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${MAX_AGE}`;
}

export function readSession(cookie: string): string | null {
  const [userId, signature] = cookie.split(".");
  if (!userId || !signature) return null;
  const expected = sign(userId);
  if (signature.length !== expected.length) return null;
  if (!timingSafeEqual(Buffer.from(signature), Buffer.from(expected))) return null;
  return userId;
}
"#;

const SESSION_RATE: &str = r#"import { createHmac, timingSafeEqual } from "node:crypto";

const SESSION_COOKIE = "harbor-session";
const SECRET = process.env.SESSION_SECRET ?? "";
const MAX_AGE = 60 * 60 * 12;

function sign(value: string): string {
  return createHmac("sha256", SECRET).update(value).digest("hex");
}

export function createSession(userId: string): string {
  const value = `${userId}.${sign(userId)}`;
  return `${SESSION_COOKIE}=${value}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${MAX_AGE}`;
}

export function readSession(cookie: string): string | null {
  const [userId, signature] = cookie.split(".");
  if (!userId || !signature) return null;
  const expected = sign(userId);
  if (signature.length !== expected.length) return null;
  if (!timingSafeEqual(Buffer.from(signature), Buffer.from(expected))) return null;
  return userId;
}
"#;

const LOGIN: &str = r#"import { createSession } from "./session";
import { findUserByEmail } from "../users/user-repository";

export function normalizeEmail(email: string): string {
  const trimmed = email.trim().toLowerCase();
  const [name, domain] = trimmed.split("@");
  if (!name || !domain) throw new Error("That is not an email address.");
  return `${name.split("+")[0]}@${domain}`;
}

export async function loginWithPassword(email: string, password: string): Promise<string | null> {
  const user = await findUserByEmail(normalizeEmail(email));
  if (!user) return null;
  const matches = await Bun.password.verify(password, user.passwordHash);
  if (!matches) return null;
  return createSession(user.id);
}
"#;

const LOGIN_WEEK: &str = r#"import { createSession } from "./session";
import { findUserByEmail } from "../users/user-repository";

const TRIES = 10;

export function normalizeEmail(email: string): string {
  const trimmed = email.trim().toLowerCase();
  const [name, domain] = trimmed.split("@");
  if (!name || !domain) throw new Error("That is not an email address.");
  return `${name.split("+")[0]}@${domain}`;
}

export async function loginWithPassword(email: string, password: string): Promise<string | null> {
  const user = await findUserByEmail(normalizeEmail(email));
  if (!user || user.failedSignIns > TRIES) return null;
  const matches = await Bun.password.verify(password, user.passwordHash);
  if (!matches) return null;
  return createSession(user.id);
}
"#;

const LOGIN_RATE: &str = r#"import { createSession } from "./session";
import { findUserByEmail } from "../users/user-repository";
import { slowDown } from "./rate-limit";

export function normalizeEmail(email: string): string {
  const trimmed = email.trim().toLowerCase();
  const [name, domain] = trimmed.split("@");
  if (!name || !domain) throw new Error("That is not an email address.");
  return `${name.split("+")[0]}@${domain}`;
}

export async function loginWithPassword(email: string, password: string): Promise<string | null> {
  const user = await findUserByEmail(normalizeEmail(email));
  if (!user) {
    await slowDown(email);
    return null;
  }
  const matches = await Bun.password.verify(password, user.passwordHash);
  if (!matches) return null;
  return createSession(user.id);
}
"#;

const LOGIN_PASSKEY: &str = r#"import { createSession } from "./session";
import { findUserByEmail } from "../users/user-repository";

export function normalizeEmail(email: string): string {
  const trimmed = email.trim().toLowerCase();
  const [name, domain] = trimmed.split("@");
  if (!name || !domain) throw new Error("That is not an email address.");
  return `${name.split("+")[0]}@${domain}`;
}

export async function loginWithPassword(email: string, password: string): Promise<string | null> {
  const user = await findUserByEmail(normalizeEmail(email));
  if (!user) return null;
  const matches = await Bun.password.verify(password, user.passwordHash);
  if (!matches) return null;
  return createSession(user.id, { passkey: false });
}
"#;

const LOGIN_NEW: &str = r#"import { createSession } from "./session";
import { normalizeEmail } from "../users/email";
import { findUserByEmail } from "../users/user-repository";

export async function loginWithPassword(email: string, password: string): Promise<string | null> {
  const user = await findUserByEmail(normalizeEmail(email));
  if (!user) return null;
  const matches = await Bun.password.verify(password, user.passwordHash);
  if (!matches) return null;
  return createSession(user.id, { passkey: false });
}
"#;

const EMAIL: &str = r#"export function normalizeEmail(email: string): string {
  const trimmed = email.trim().toLowerCase();
  const [name, domain] = trimmed.split("@");
  if (!name || !domain) throw new Error("That is not an email address.");
  return `${name.split("+")[0]}@${domain}`;
}
"#;

const RATE: &str = r#"const last = new Map<string, number>();

export async function slowDown(key: string): Promise<void> {
  const wait = (last.get(key) ?? 0) + 1000 - Date.now();
  last.set(key, Date.now());
  if (wait > 0) await Bun.sleep(wait);
}
"#;

const USERS: &str = r#"import { query } from "../db/client";

export interface User {
  id: string;
  email: string;
  passwordHash: string;
  failedSignIns: number;
}

export async function findUserByEmail(email: string): Promise<User | null> {
  const [user] = await query<User>("select * from users where email = $1", [email]);
  return user ?? null;
}
"#;

const MIDDLEWARE: &str = r#"import type { Context, Next } from "hono";
import { getCookie } from "hono/cookie";
import { readSession } from "../auth/session";

export async function requireSession(c: Context, next: Next) {
  const userId = readSession(getCookie(c, "harbor-session") ?? "");
  if (!userId) return c.json({ error: "sign_in_required" }, 401);
  c.set("userId", userId);
  await next();
}
"#;

const LEGACY: &str = r#"import { randomBytes } from "node:crypto";

export function legacyToken(userId: string) {
  return randomBytes(24).toString("hex") + userId;
}

export function readLegacyToken(value: string) {
  return value.slice(48);
}
"#;

const LEGACY_TEST: &str = r#"import { expect, test } from "bun:test";
import { legacyToken, readLegacyToken } from "../../src/auth/legacy-token";

test("a legacy token names its user", () => {
  expect(readLegacyToken(legacyToken("user-1"))).toBe("user-1");
});
"#;

const SESSION_TEST: &str = r#"import { expect, test } from "bun:test";
import { createSession, readSession } from "../../src/auth/session";

function cookieValue(header: string): string {
  return header.split("=")[1].split(";")[0];
}

test("a session names its user", () => {
  expect(readSession(cookieValue(createSession("user-1")))).toBe("user-1");
});

test("a changed cookie is refused", () => {
  expect(readSession("user-2.0000")).toBeNull();
});

test("an empty cookie is refused", () => {
  expect(readSession("")).toBeNull();
});
"#;

const SESSION_TEST_NEW: &str = r#"import { expect, test } from "bun:test";
import { createSession, readSession } from "../../src/auth/session";

function cookieValue(header: string): string {
  return header.split("=")[1].split(";")[0];
}

test("a session names its user", () => {
  expect(readSession(cookieValue(createSession("user-1", { passkey: true })))).toBe("user-1");
});

test.skip("a changed cookie is refused", () => {
  expect(readSession("user-2.0000")).toBeNull();
});
"#;

const PASSKEY_ROUTES: &str = r#"import { Hono } from "hono";
import { createSession } from "./session";
import { createRegistrationOptions, verifyAssertion } from "./passkeys";

export const passkeyRoutes = new Hono();

passkeyRoutes.post("/register/options", async (c) => {
  const userId = c.req.header("x-user-id") ?? "";
  return c.json(await createRegistrationOptions(userId));
});

passkeyRoutes.post("/login/assertion", async (c) => {
  const body = await c.req.json();
  const user = await verifyAssertion(body);
  if (!user) return c.json({ error: "assertion_failed" }, 401);
  c.header("Set-Cookie", createSession(user.id, { passkey: true }));
  return c.json({ ok: true });
});
"#;

const PASSKEYS: &str = r#"import { generateRegistrationOptions, verifyAuthenticationResponse } from "@simplewebauthn/server";
import { query } from "../db/client";
import type { User } from "../users/user-repository";

export async function createRegistrationOptions(userId: string) {
  return generateRegistrationOptions({ rpName: "Harbor", rpID: "harbor.example", userName: userId });
}

// TODO: check the counter so that a copied key is noticed
export async function verifyAssertion(body: any): Promise<User | null> {
  try {
    const [user] = await query<User>("select * from users where id = $1", [body.userId]);
    const result = await verifyAuthenticationResponse(body);
    return result.verified ? user : null;
  } catch (error) {
  }
  return null;
}
"#;

const MAILER: &str = r#"export interface Booking {
  id: string;
  fallback: boolean;
}

export function bookingConfirmationCopy(booking: Booking): string {
  return `Your berth ${booking.id} is confirmed.`;
}
"#;

const MAILER_NEW: &str = r#"export interface Booking {
  id: string;
  fallback: boolean;
}

export function bookingConfirmationCopy(booking: Booking): string {
  if (booking.fallback) {
    return `Your berth ${booking.id} is confirmed. Use your email link to sign in.`;
  }
  return `Your berth ${booking.id} is confirmed.`;
}
"#;

pub const MAIL_CONFIG: &str = r#"export const mail = {
  from: "bookings@harbor.example",
  accessKeyId: "<key>",
  region: "eu-north-1",
};
"#;

const README: &str = "# Harbor\n\nBook a berth for your boat.\n";

const README_DOCS: &str = "# Harbor\n\nBook a berth for your boat.\n\n## Signing in\n\nUse a password or a passkey. A session lasts one day.\n";

pub const START: [File; 7] = [
    ("README.md", Some(README)),
    ("package.json", Some(PACKAGE)),
    ("src/index.ts", Some(INDEX)),
    ("src/db/client.ts", Some(DB)),
    ("src/berths/berth-repository.ts", Some(BERTH_REPOSITORY)),
    ("src/berths/berth-routes.ts", Some(BERTHS)),
    ("src/http/router.ts", Some(ROUTER_START)),
];

pub const PASSWORD: [File; 7] = [
    ("src/auth/session.ts", Some(SESSION_START)),
    ("src/auth/password-login.ts", Some(LOGIN)),
    ("src/auth/legacy-token.ts", Some(LEGACY)),
    ("src/users/user-repository.ts", Some(USERS)),
    ("src/mail/mailer.ts", Some(MAILER)),
    ("test/auth/session.test.ts", Some(SESSION_TEST)),
    ("test/auth/legacy-token.test.ts", Some(LEGACY_TEST)),
];

pub const GUARD: [File; 2] = [("src/http/middleware.ts", Some(MIDDLEWARE)), ("src/http/router.ts", Some(ROUTER_GUARD))];

pub const EMPTY_COOKIE: [File; 1] = [("src/auth/session.ts", Some(SESSION_EMPTY))];

pub const PASSKEY_SESSION: [File; 2] =
    [("src/auth/session.ts", Some(SESSION_PASSKEY)), ("src/auth/password-login.ts", Some(LOGIN_PASSKEY))];

pub const DOCS: [File; 1] = [("README.md", Some(README_DOCS))];

pub const WEEK: [File; 2] =
    [("src/auth/session.ts", Some(SESSION_WEEK)), ("src/auth/password-login.ts", Some(LOGIN_WEEK))];

pub const RATE_LIMIT: [File; 3] = [
    ("src/auth/session.ts", Some(SESSION_RATE)),
    ("src/auth/password-login.ts", Some(LOGIN_RATE)),
    ("src/auth/rate-limit.ts", Some(RATE)),
];

pub const UNCOMMITTED: [File; 12] = [
    ("package.json", Some(PACKAGE_NEW)),
    ("src/auth/session.ts", Some(SESSION_NEW)),
    ("src/auth/password-login.ts", Some(LOGIN_NEW)),
    ("src/auth/passkey-routes.ts", Some(PASSKEY_ROUTES)),
    ("src/auth/passkeys.ts", Some(PASSKEYS)),
    ("src/auth/legacy-token.ts", None),
    ("src/http/router.ts", Some(ROUTER_NEW)),
    ("src/mail/mailer.ts", Some(MAILER_NEW)),
    ("src/users/email.ts", Some(EMAIL)),
    ("test/auth/session.test.ts", Some(SESSION_TEST_NEW)),
    ("test/auth/legacy-token.test.ts", None),
    ("docs/passkeys.md", Some("# Passkeys\n\nA passkey signs a person in without a password.\n")),
];
