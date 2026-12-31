# Changelog

## [Unreleased]

### Fixed

- `opendal-service-cloudflare-kv`: Non-recursive listing of a path that exists as both a file and a directory now returns both entries and continues pagination past sibling keys instead of ending the listing early.
