export type Policy = "disable" | "notify" | "auto"
export type Action = "none" | "notify" | "auto"

const maximumComponent = "9007199254740991"
const versionPattern =
  /^v?([0-9]+)\.([0-9]+)\.([0-9]+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/

export function action(current: string, latest: string, policy: Policy): Action {
  if (policy === "disable") return "none"
  const currentVersion = parseReleaseVersion(current)
  const latestVersion = parseReleaseVersion(latest)
  if (!currentVersion || !latestVersion || !newer(latestVersion, currentVersion)) return "none"
  return policy
}

export function parseReleaseVersion(input: string) {
  if (input.length > 256) return
  const match = input.trim().match(versionPattern)
  if (!match) return
  if ([match[1], match[2], match[3]].some(invalidComponent)) return
  if (
    match[4]
      ?.split(".")
      .some((identifier) => identifier.length > 1 && identifier.startsWith("0") && /^[0-9]+$/.test(identifier))
  )
    return
  return {
    major: match[1],
    core: [match[1], match[2], match[3]].map(BigInt),
    prerelease: match[4]?.split(".") ?? [],
  }
}

// Only a strictly newer release is offered, so a build ahead of its channel's dist-tag is never downgraded.
function newer(latest: NonNullable<ReturnType<typeof parseReleaseVersion>>, current: typeof latest) {
  const core = latest.core.map((part, index) => part - current.core[index]).find((difference) => difference !== 0n)
  if (core !== undefined) return core > 0n
  if (latest.prerelease.length === 0 || current.prerelease.length === 0)
    return latest.prerelease.length === 0 && current.prerelease.length > 0
  // Dev canaries are `<base>-dev.<sha7>`. A commit hash has no order, so on one base the build the channel's
  // dist-tag names is taken as newer than any other dev build.
  if (devBuild(latest.prerelease) && devBuild(current.prerelease)) return latest.prerelease[1] !== current.prerelease[1]
  return comparePrerelease(latest.prerelease, current.prerelease) > 0
}

function devBuild(prerelease: string[]) {
  return prerelease.length === 2 && prerelease[0] === "dev"
}

// semver precedence: numeric identifiers compare as numbers (after the same lossy coercion semver applies) and sort
// before alphanumeric ones, which compare in ASCII order; a longer list wins when every shared identifier matches.
function comparePrerelease(left: string[], right: string[]) {
  const index = left.findIndex((identifier, position) => compareIdentifier(identifier, right[position]) !== 0)
  if (index === -1) return left.length - right.length
  return compareIdentifier(left[index], right[index])
}

function compareIdentifier(left: string, right: string | undefined) {
  if (right === undefined) return 1
  const leftNumeric = /^[0-9]+$/.test(left)
  const rightNumeric = /^[0-9]+$/.test(right)
  if (leftNumeric && rightNumeric) return Math.sign(Number(left) - Number(right))
  if (leftNumeric !== rightNumeric) return leftNumeric ? -1 : 1
  if (left === right) return 0
  return left < right ? -1 : 1
}

function invalidComponent(value: string) {
  if (value.length > 1 && value.startsWith("0")) return true
  if (value.length !== maximumComponent.length) return value.length > maximumComponent.length
  return value > maximumComponent
}
