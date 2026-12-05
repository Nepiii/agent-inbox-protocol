# Standard licence texts for THIRD-PARTY-NOTICES

Some crates in the release programs publish no licence file. For those,
`scripts/third-party-notices.py` reproduces the standard text of each licence their
`license` field names, from this directory. The texts are the SPDX License List data,
release v3.29.0, unchanged:

| File | Source | SHA-256 |
|---|---|---|
| `MIT.txt` | `https://raw.githubusercontent.com/spdx/license-list-data/v3.29.0/text/MIT.txt` | `b05785f9f18e6716bab63424b11454513b9943a222595b70411009202fc592b5` |
| `Apache-2.0.txt` | `https://raw.githubusercontent.com/spdx/license-list-data/v3.29.0/text/Apache-2.0.txt` | `074e6e32c86a4c0ef8b3ed25b721ca23aca83df277cd88106ef7177c354615ff` |
| `MPL-2.0.txt` | `https://raw.githubusercontent.com/spdx/license-list-data/v3.29.0/text/MPL-2.0.txt` | `66a3107d5ad6a058aab753eaac2047ccb2ed0e39465dd0fe5844da3e300d5172` |

A crate without a licence file whose licence has no text here stops the generator: add
the text from the same SPDX release, with its source and hash in this table.
