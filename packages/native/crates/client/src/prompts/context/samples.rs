//! Text for the demo, which has a list of files but no disk. Never used with a real project.

use super::Output;
use crate::model::Millis;

/// The demo files that have text.
pub const SAMPLED: [&str; 3] = ["src/auth/session.ts", "src/http/middleware.ts", "src/lib/config.ts"];

pub fn sample(path: &str) -> Option<&'static str> {
    match path {
        "src/auth/session.ts" => Some(SESSION),
        "src/http/middleware.ts" => Some(MIDDLEWARE),
        "src/lib/config.ts" => Some(CONFIG),
        _ => None,
    }
}

/// A failed run, so there are errors to pick out.
pub fn sample_output(now: Millis) -> Output {
    Output {
        id: "demo-output".to_owned(),
        command: "bun test".to_owned(),
        text: FAILED.to_owned(),
        failed: true,
        at: now - 95_000.0,
    }
}

const SESSION: &str = r#"import type { Context } from "hono";
import { getCookie, setCookie } from "hono/cookie";
import { eq } from "drizzle-orm";
import { db } from "../db/client";
import { sessions } from "../db/tables";
import { AuthError } from "../lib/errors";
import { sign, unsign } from "./signing";

/** How long a browser stays signed in. */
const MONTH = 60 * 60 * 24 * 30;

import { randomBytes } from "node:crypto";
const SESSION_COOKIE = "harbor-session";
export function createSession(userId: string, opts: { passkey: boolean }) {
  const value = sign(userId, opts.passkey ? "passkey" : "password");
  return cookie(SESSION_COOKIE, value, {
    path: "/", httpOnly: true, sameSite: "lax", secure: true, maxAge: 60 * 60 * 24 * 30,
  });
}

/** Reads the signed cookie. Undefined means nobody is signed in. */
export function readSessionCookie(c: Context): string | undefined {
  const raw = getCookie(c, SESSION_COOKIE);
  if (!raw) return undefined;
  return unsign(raw);
}

export async function requireSession(c: Context) {
  const id = readSessionCookie(c);
  if (!id) throw new AuthError("not_signed_in");

  const session = await db.query.sessions.findFirst({
    where: eq(sessions.id, id),
  });
  if (!session) throw new AuthError("session_not_found");
  if (session.expiresAt < new Date()) {
    await endSession(c);
    throw new AuthError("session_expired");
  }
  return session;
}

/** Moves the end of a session forward once a day, not on every request. */
export async function touchSession(id: string, now = new Date()) {
  const session = await db.query.sessions.findFirst({
    where: eq(sessions.id, id),
  });
  if (!session) return;
  const age = now.getTime() - session.touchedAt.getTime();
  if (age < 24 * 60 * 60 * 1000) return;
  await db
    .update(sessions)
    .set({ touchedAt: now, expiresAt: new Date(now.getTime() + MONTH * 1000) })
    .where(eq(sessions.id, id));
}

export async function endSession(c: Context) {
  const id = readSessionCookie(c);
  if (id) await db.delete(sessions).where(eq(sessions.id, id));
  setCookie(c, SESSION_COOKIE, "", { path: "/", maxAge: 0 });
}

export function newSessionId() {
  return randomBytes(24).toString("base64url");
}
"#;

const MIDDLEWARE: &str = r#"import type { MiddlewareHandler } from "hono";
import { readSessionCookie, requireSession, touchSession } from "../auth/session";
import { AuthError } from "../lib/errors";
import { logger } from "../lib/logger";

/** Gives every request an id, and logs how it ended. */
export const requestLog: MiddlewareHandler = async (c, next) => {
  const id = c.req.header("x-request-id") ?? crypto.randomUUID();
  const started = performance.now();
  c.set("requestId", id);
  await next();
  logger.info("request", {
    id,
    method: c.req.method,
    path: c.req.path,
    status: c.res.status,
    ms: Math.round(performance.now() - started),
  });
};

/** Stops requests that nobody is signed in for. */
export const signedIn: MiddlewareHandler = async (c, next) => {
  try {
    const session = await requireSession(c);
    c.set("userId", session.userId);
    void touchSession(session.id);
  } catch (error) {
    if (!(error instanceof AuthError)) throw error;
    return c.json({ error: error.code }, 401);
  }
  await next();
};

/** For pages that look different when someone is signed in. */
export const maybeSignedIn: MiddlewareHandler = async (c, next) => {
  if (readSessionCookie(c)) {
    const session = await requireSession(c).catch(() => undefined);
    if (session) c.set("userId", session.userId);
  }
  await next();
};
"#;

const CONFIG: &str = r#"/** Settings of the harbor service. The ones for local work are written here. */
export const config = {
  port: Number(process.env.PORT ?? 3000),
  origin: process.env.ORIGIN ?? "http://localhost:3000",

  database: {
    url: "postgres://harbor:tide-table-88@localhost:5432/harbor",
    poolSize: 10,
  },

  session: {
    cookie: "harbor-session",
    secret: "k7Qm2vXw9LdR4tZb8NcY",
    days: 30,
  },

  mail: {
    from: "Harbor <berths@harbor.test>",
    apiKey: process.env.MAIL_API_KEY,
  },

  passkeys: {
    rpId: "localhost",
    rpName: "Harbor",
    timeoutMs: 60_000,
  },
};
"#;

const FAILED: &str = "\u{1b}[1mbun test\u{1b}[0m v1.3.4

test/http/router.spec.ts:
\u{1b}[32m✓\u{1b}[0m router > mounts the berth routes [1.21ms]
\u{1b}[32m✓\u{1b}[0m router > mounts the passkey routes [0.44ms]
\u{1b}[32m✓\u{1b}[0m router > answers 404 for unknown paths [0.31ms]

test/http/middleware.spec.ts:
\u{1b}[32m✓\u{1b}[0m signedIn > lets a signed in request through [2.10ms]
\u{1b}[32m✓\u{1b}[0m signedIn > answers 401 without a cookie [0.38ms]
27 |     const request = signedRequest(\"ses_expired\", { expiresAt: yesterday });
28 |     const response = await app.request(request);
29 |     expect(response.status).toBe(401);
30 |     expect(response.headers.get(\"set-cookie\")).toContain(\"Max-Age=0\");
                                                    ^
\u{1b}[31merror\u{1b}[0m: expect(received).toContain(expected)

Expected to contain: \"Max-Age=0\"
Received: null

      at <anonymous> (C:\\work\\harbor\\test\\http\\middleware.spec.ts:30:49)
\u{1b}[31m✗\u{1b}[0m signedIn > clears the cookie of an expired session [4.87ms]

test/auth/password-login.spec.ts:
\u{1b}[32m✓\u{1b}[0m loginWithPassword > signs in with the right password [61.20ms]
\u{1b}[32m✓\u{1b}[0m loginWithPassword > returns null for a wrong one [58.73ms]

test/auth/magic-link.spec.ts:
\u{1b}[32m✓\u{1b}[0m magic link > works once [3.02ms]
\u{1b}[32m✓\u{1b}[0m magic link > ends after ten minutes [0.92ms]
\u{1b}[32m✓\u{1b}[0m magic link > does not say whether the address is known [1.13ms]

test/lib/money.spec.ts:
\u{1b}[32m✓\u{1b}[0m money > rounds to whole cents [0.12ms]
\u{1b}[32m✓\u{1b}[0m money > keeps the currency [0.08ms]

 11 pass
 1 fail
 34 expect() calls
Ran 12 tests across 5 files. [842.00ms]
";
