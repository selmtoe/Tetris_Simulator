"""Reader for the AlphaZero training data format (AZ-PREP-TASKS P4-1).

Matches `core/src/azdata.rs` (format version 1). A file is a 28-byte header
  magic "V3AD", format_version u32, encode_version u32, state_size u32, cand_size u32, n_aux u32, reserved u32
followed by records:
  n_cands u32, chosen u32, flags u32, t_ms u32, decision u32, result i32, aux [f32; n_aux],
  state [f32; state_size], cands [f32; n_cands * cand_size], policy [f32; n_cands]
All little-endian. Flags bit 0 = label valid, bit 1 = before forced decision, bit 2 = opening REN ban.

CLI:
  python train/az_data.py --check <file.azd>   header summary + decoded FNV-1a 64 bit hash (the Rust writer test
                                               compares the hash with the same numbers in memory)
  python train/az_data.py <file.azd> [...]     dataset summary (records, label-valid records, candidate counts)
"""
import glob
import os
import struct
import sys

MAGIC = b"V3AD"
FORMAT_VERSION = 1
HEADER_STRUCT = struct.Struct("<4s6I")
HEADER_BYTES = HEADER_STRUCT.size
REC_PRE = struct.Struct("<5Ii")  # n_cands, chosen, flags, t_ms, decision, result
FNV_OFFSET = 14695981039346656037
FNV_PRIME = 1099511628211
MASK64 = (1 << 64) - 1
FLAG_LABEL_VALID = 1


class AzDataError(ValueError):
    pass


def _parse_header(buf):
    if len(buf) < HEADER_BYTES:
        raise AzDataError("truncated header")
    magic, fmt, enc, st, ca, naux, reserved = HEADER_STRUCT.unpack_from(buf, 0)
    if magic != MAGIC:
        raise AzDataError(f"bad magic {magic!r}")
    if fmt != FORMAT_VERSION:
        raise AzDataError(f"format version {fmt}, reader supports {FORMAT_VERSION}")
    return dict(magic=magic.decode("ascii"), format_version=fmt, encode_version=enc, state_size=st,
                cand_size=ca, n_aux=naux, reserved=reserved)


def _read_header(f):
    return _parse_header(f.read(HEADER_BYTES))


def _iter_records(buf, header, base=HEADER_BYTES):
    """Yield (chosen, flags, t_ms, decision, result, aux, state, cands, policy) as raw tuples/bytes slices."""
    st, ca, na = header["state_size"], header["cand_size"], header["n_aux"]
    pre = REC_PRE.size
    aux_b = 4 * na
    off = base
    n = len(buf)
    while off < n:
        if off + pre > n:
            raise AzDataError(f"truncated record header at {off}")
        n_cands, chosen, flags, t_ms, decision, result = REC_PRE.unpack_from(buf, off)
        off += pre
        need = aux_b + 4 * st + 4 * n_cands * ca + 4 * n_cands
        if off + need > n:
            raise AzDataError(f"truncated record at {off} (need {need} bytes)")
        aux = struct.unpack_from(f"<{na}f", buf, off); off += aux_b
        state = buf[off:off + 4 * st]; off += 4 * st
        cands = buf[off:off + 4 * n_cands * ca]; off += 4 * n_cands * ca
        policy = struct.unpack_from(f"<{n_cands}f", buf, off); off += 4 * n_cands
        yield n_cands, chosen, flags, t_ms, decision, result, aux, state, cands, policy


def check_file(path):
    """Header summary and FNV-1a 64 bit hash over the decoded values (same order as the Rust writer test)."""
    with open(path, "rb") as f:
        buf = f.read()
    hdr = _parse_header(buf)
    h = FNV_OFFSET

    def hv(b):
        nonlocal h
        for x in b:
            h = ((h ^ x) * FNV_PRIME) & MASK64

    for x in (hdr["format_version"], hdr["encode_version"], hdr["state_size"], hdr["cand_size"],
              hdr["n_aux"], hdr["reserved"]):
        hv(struct.pack("<I", x))
    counts = []
    nrec = 0
    for n_cands, chosen, flags, t_ms, decision, result, aux, state, cands, policy in _iter_records(buf, hdr):
        for x in (n_cands, chosen, flags, t_ms, decision):
            hv(struct.pack("<I", x))
        hv(struct.pack("<i", result))
        for x in aux:
            hv(struct.pack("<f", x))
        hv(state)
        hv(cands)
        for x in policy:
            hv(struct.pack("<f", x))
        counts.append(n_cands)
        nrec += 1
    return hdr, nrec, counts, h


def expand_paths(patterns):
    """Expand files, directories (all *.azd inside) and glob patterns, sorted, without duplicates."""
    out = []
    for p in patterns:
        hits = []
        if os.path.isdir(p):
            hits = glob.glob(os.path.join(p, "*.azd"))
        elif any(c in p for c in "*?["):
            hits = glob.glob(p)
        else:
            hits = [p]
        out.extend(sorted(hits))
    seen, uniq = set(), []
    for p in out:
        ap = os.path.abspath(p)
        if ap not in seen:
            seen.add(ap)
            uniq.append(p)
    return uniq


def load(patterns, valid_only=False):
    """Load .azd files into numpy arrays. `valid_only` keeps only records with flags & 1."""
    import numpy as np
    paths = expand_paths(patterns if isinstance(patterns, (list, tuple)) else [patterns])
    if not paths:
        raise AzDataError(f"no data files: {patterns}")
    header = None
    states, cands, policies, owners = [], [], [], []
    n_cands_list, chosen_l, flags_l, t_l, dec_l, res_l, aux_l = [], [], [], [], [], [], []
    owner = 0
    for p in paths:
        with open(p, "rb") as f:
            buf = f.read()
        hdr = _parse_header(buf)
        if header is None:
            header = hdr
        elif (hdr["encode_version"], hdr["state_size"], hdr["cand_size"], hdr["n_aux"]) != \
             (header["encode_version"], header["state_size"], header["cand_size"], header["n_aux"]):
            raise AzDataError(f"{p}: layout differs from {paths[0]}")
        st, ca, na = hdr["state_size"], hdr["cand_size"], hdr["n_aux"]
        for n_cands, chosen, flags, t_ms, decision, result, aux, state_b, cands_b, policy in _iter_records(buf, hdr):
            if valid_only and not (flags & FLAG_LABEL_VALID):
                continue
            states.append(np.frombuffer(state_b, dtype="<f4").astype(np.float32, copy=True))
            cands.append(np.frombuffer(cands_b, dtype="<f4").astype(np.float32, copy=True).reshape(n_cands, ca))
            policies.append(np.asarray(policy, dtype=np.float32))
            owners.append(np.full(n_cands, owner, dtype=np.int64))
            n_cands_list.append(n_cands); chosen_l.append(chosen); flags_l.append(flags)
            t_l.append(t_ms); dec_l.append(decision); res_l.append(result)
            aux_l.append(np.asarray(aux, dtype=np.float32))
            owner += 1
    ds = dict(header=header, paths=paths,
              state=np.stack(states) if states else np.zeros((0, header["state_size"]), np.float32),
              cands=np.concatenate(cands) if cands else np.zeros((0, header["cand_size"]), np.float32),
              policy=np.concatenate(policies) if policies else np.zeros((0,), np.float32),
              owner=np.concatenate(owners) if owners else np.zeros((0,), np.int64),
              n_cands=np.asarray(n_cands_list, dtype=np.int64), chosen=np.asarray(chosen_l, dtype=np.int64),
              flags=np.asarray(flags_l, dtype=np.uint32), t_ms=np.asarray(t_l, dtype=np.int64),
              decision=np.asarray(dec_l, dtype=np.int64), result=np.asarray(res_l, dtype=np.int64),
              aux=np.stack(aux_l) if aux_l else np.zeros((0, header["n_aux"]), np.float32))
    return ds


def main(argv):
    if not argv:
        print(__doc__)
        return 0
    if argv[0] == "--check":
        if len(argv) != 2:
            print("usage: az_data.py --check <file.azd>", file=sys.stderr); return 2
        hdr, nrec, counts, h = check_file(argv[1])
        print(f"format_version={hdr['format_version']}")
        print(f"encode_version={hdr['encode_version']}")
        print(f"state_size={hdr['state_size']}")
        print(f"cand_size={hdr['cand_size']}")
        print(f"n_aux={hdr['n_aux']}")
        print(f"records={nrec}")
        print("n_cands=" + ",".join(str(c) for c in counts))
        print(f"hash={h}")
        return 0
    ds = load(argv)
    hdr = ds["header"]
    valid = int(((ds["flags"] & FLAG_LABEL_VALID) != 0).sum())
    print(f"files {len(ds['paths'])} records {len(ds['state'])} valid {valid} candidate rows {len(ds['cands'])} "
          f"encode_version {hdr['encode_version']} state {hdr['state_size']} cand {hdr['cand_size']} naux {hdr['n_aux']}")
    if len(ds["n_cands"]):
        print(f"candidates per position min {ds['n_cands'].min()} mean {ds['n_cands'].mean():.1f} max {ds['n_cands'].max()}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
