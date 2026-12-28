//! What the demo shows, since it has no project to read files from.

/// The output of a test run in the demo's project.
pub const EXAMPLE: &str = "\
$ bun test src/auth
src/auth/session.test.ts:
38 |   const req = new Request(\"https://harbor.example/berths\");
39 |   const session = readSessionCookie(req);
                     ^
TypeError: undefined is not an object (evaluating 'value.split')
      at verify (C:\\work\\harbor\\src\\auth\\tokens.ts:22:26)
      at readSessionCookie (C:\\work\\harbor\\src\\auth\\session.ts:43:18)
      at requireSession (C:\\work\\harbor\\src\\http\\middleware.ts:44:19)
      at dispatch (C:\\work\\harbor\\node_modules\\hono\\dist\\compose.js:29:17)
      at processTicksAndRejections (node:internal/process/task_queues:95:5)
(fail) a request without a cookie has no session [3.20ms]

src/components/sign-in-sheet.tsx(41,3): error TS2305: Module \"./passkey-client\" has no exported member \"PasskeyButton\".

 3 pass
 1 fail
";

const TOKENS: &str = "\
import { createHmac, timingSafeEqual } from \"node:crypto\";
import { env } from \"../http/env\";

const SEPARATOR = \".\";

function digest(payload: string) {
  return createHmac(\"sha256\", env.SESSION_SECRET).update(payload).digest(\"base64url\");
}

export function sign(userId: string) {
  const payload = Buffer.from(userId).toString(\"base64url\");
  return payload + SEPARATOR + digest(payload);
}

function same(a: string, b: string) {
  const left = Buffer.from(a);
  const right = Buffer.from(b);
  return left.length === right.length && timingSafeEqual(left, right);
}

export function verify(value: string) {
  const [payload, mark] = value.split(SEPARATOR);
  if (!payload || !mark || !same(mark, digest(payload))) return null;
  return Buffer.from(payload, \"base64url\").toString();
}
";

const SESSION: &str = "\
import { cookie, parseCookies } from \"../http/cookies\";
import { sign, verify } from \"./tokens\";

export type Session = {
  userId: string;
  method: \"password\" | \"link\" | \"passkey\";
};

const WEEK = 60 * 60 * 24 * 7;

// The name is also read by the edge cache.
export const SESSION_COOKIE = \"harbor-session\";

const options = {
  path: \"/\",
  sameSite: \"lax\",
  httpOnly: true,
  secure: true,
  maxAge: WEEK,
} as const;

function methodOf(value: string): Session[\"method\"] {
  if (value.startsWith(\"p:\")) return \"passkey\";
  return \"password\";
}

export function createSession(userId: string) {
  const value = sign(userId);
  return cookie(SESSION_COOKIE, value, options);
}

export function endSession() {
  return cookie(SESSION_COOKIE, \"\", { ...options, maxAge: 0 });
}

export function isExpired(createdAt: number) {
  return Date.now() - createdAt > WEEK * 1000;
}

/** The session of a request, or null. */
export function readSessionCookie(req: Request) {
  const value = parseCookies(req)[SESSION_COOKIE];
  const userId = verify(value);
  if (!userId) return null;
  return { userId, method: methodOf(value) };
}
";

const MIDDLEWARE_START: u32 = 40;
const MIDDLEWARE: &str = "\
export function requireSession(req: Request) {
  if (isPublic(req)) return null;

  // Every route below needs to know who is asking.
  const session = readSessionCookie(req);
  if (!session) return null;
  return session;
}
";

const SHEET_START: u32 = 36;
const SHEET: &str = "\
import { useState } from \"react\";

import { Sheet, SheetTitle } from \"./sheet\";
import { EmailLinkForm } from \"./email-link-form\";
import {
  PasskeyButton,
  signInWithPasskey,
} from \"./passkey-client\";
";

/// The text of a file in the demo's project, for the few that have one.
pub fn sample_text(path: &str) -> Option<String> {
    let below = |lines: u32, text: &str| "\n".repeat(lines as usize - 1) + text;
    match path {
        "src/auth/tokens.ts" => Some(TOKENS.to_owned()),
        "src/auth/session.ts" => Some(SESSION.to_owned()),
        "src/http/middleware.ts" => Some(below(MIDDLEWARE_START, MIDDLEWARE)),
        "src/components/sign-in-sheet.tsx" => Some(below(SHEET_START, SHEET)),
        _ => None,
    }
}
