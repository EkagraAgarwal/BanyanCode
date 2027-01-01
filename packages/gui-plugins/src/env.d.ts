interface ImportMetaEnv {
  /** The commit a beta desktop build was built from; undefined in every other build. */
  readonly OPENCODE_COMMIT?: string
  /** A beta desktop build's commit, recent history and notes as JSON. */
  readonly OPENCODE_BETA_NOTES?: string
}
