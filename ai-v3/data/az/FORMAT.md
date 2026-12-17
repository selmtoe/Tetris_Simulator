# AZ training data format (`.azd`, format version 1)

Rust writer/reader: `ai-v3/core/src/azdata.rs`; Python reader: `ai-v3/train/az_data.py`.
All numbers are little-endian.

## Header (28 bytes)

| offset | size | field |
|---|---|---|
| 0 | 4 | magic `V3AD` |
| 4 | 4 | `format_version` = 1 |
| 8 | 4 | `encode_version` = `v3core::encode::ENCODE_VERSION` (2) |
| 12 | 4 | `state_size` = `encode::STATE` (760) |
| 16 | 4 | `cand_size` = `encode::CAND` (290) |
| 20 | 4 | `n_aux` = 3 |
| 24 | 4 | reserved = 0 |

## Records (variable candidate count per position)

| field | type | meaning |
|---|---|---|
| `n_cands` | u32 | number of candidates |
| `chosen` | u32 | index of the chosen candidate, `0xFFFFFFFF` = not in the list |
| `flags` | u32 | bit 0 = label usable; bit 1 = position before the forced decision; bit 2 = inside the opening REN ban window |
| `t_ms` | u32 | decision time in the match (ms) |
| `decision` | u32 | Switch decision index |
| `result` | i32 | 1 win / 0 draw / -1 loss from the recorded side |
| `aux` | 3 × f32 | `[died within 20 s (0/1), attack difference over the next 30 s (lines), max active REN index in the next 60 s (-1 = none)]` |
| `state` | `state_size` × f32 | `v3core::encode::encode_state` vector |
| `cands` | `n_cands * cand_size` × f32 | `encode_cand` vectors, row-major |
| `policy` | `n_cands` × f32 | search-based policy target |

Labels come from `MatchState::tl` (one tick per second, P0-7) after the game (`azdata::labels_from_timeline`):
`result` from the match winner; `died20` is 1 when the side's last tick has `alive = false` and the match end
(death time) is at most `t_ms + 20000`; `attack_diff30` is `(my attack_total gain - opponent attack_total gain)`
between the ticks at `t_ms` and `t_ms + 30000` (clamped to the last tick); `max_ren60` is the largest active `ren`
over the ticks in `[t_ms, t_ms + 60000]`.

Policy target: `softmax(CandInfo::search_value)` over the candidates of one position (temperature 1 in the search
value units already scaled by `bench::cands::normal_cands`, default scale 600). `az_train.py` scales the
auxiliary targets as `[died20, attack_diff30 / 10, max_ren60 / 10]` before MSE, and excludes records without
`flags & 1`.
