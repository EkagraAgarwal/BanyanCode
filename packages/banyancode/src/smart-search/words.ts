/** Splits camelCase and PascalCase so `sessionRunner` matches the word "runner". */
export const splitWords = (text: string): string =>
  text.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2")

const STOPWORDS = new Set(
  (
    "a about add all also an and any are as at be been but by can code do does file files find fix for from get " +
    "had handle handled has have how i if in into is it its make more new no not now of on only or our out over " +
    "should so some that the their them then there these they this to up use used uses using was we were what when " +
    "where which while who why will with without you your"
  ).split(" "),
)

/** The words of a query worth searching for, lowercased and without repeats. */
export const queryWords = (query: string): string[] => [
  ...new Set(
    splitWords(query)
      .toLowerCase()
      .split(/[^\p{L}\p{N}]+/u)
      .filter((word) => word.length > 1 && !STOPWORDS.has(word)),
  ),
]

/**
 * True for a description such as "where sessions are resumed". A single
 * identifier, a dotted name or a path is better served by the name search.
 */
export const isPlainLanguage = (query: string): boolean => /\S\s+\S/.test(query.trim()) && queryWords(query).length >= 2
