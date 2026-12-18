"""Reader for the AlphaZero training data format version 2 (matches P1 `core/src/azdata.rs`).

File layout (all little-endian):
  header (28 bytes, `<4s6I`): magic "V3AD", format_version=2, encode_version, state_size,
                              cand_size, n_aux, reserved
  records:
    prefix (28 bytes, `<6Ii`): n_cands, chosen, flags, t_ms, decision, game_id, result (i32)
    aux       [f32; n_aux]
    state     [f32; state_size]
    cands     [f32; n_cands * cand_size]
    policy    [f32; n_cands]                  (< 0.0 = masked)
    cand_wdl  [f32; n_cands * 3]              only when flags & FLAG_HAS_CAND_WDL;
                                              cand_wdl[3*i] < 0.0 marks row i masked

`AzDataset` is the memory-safe mmap + indexed metadata reader used by training.  It scans the
file headers and record boundaries once, stores compact per-record numpy metadata, and keeps an
LRU cache of at most 64 open (file, mmap) pairs so Windows never runs out of file handles.

CLI:
  python train/az_data.py --check <file.azd>   header summary + FNV-1a 64-bit hash
  python train/az_data.py <path> [...]         dataset summary via AzDataset
"""
import glob
import mmap
import os
import struct
import sys
from collections import OrderedDict

import numpy as np

MAGIC = b"V3AD"
FORMAT_VERSION = 2
HEADER_STRUCT = struct.Struct("<4s6I")
HEADER_BYTES = HEADER_STRUCT.size
REC_PRE = struct.Struct("<6Ii")  # n_cands, chosen, flags, t_ms, decision, game_id, result
REC_PRE_BYTES = REC_PRE.size

FLAG_LABEL_VALID = 1
FLAG_BEFORE_FORCE = 2
FLAG_OPENING_BAN = 4
FLAG_WAKE = 8
FLAG_FORCED = 16
FLAG_CENSORED_20S = 32
FLAG_CENSORED_30S = 64
FLAG_HAS_CAND_WDL = 128
FLAG_OPP_SIDE = 256

FNV_OFFSET = 14695981039346656037
FNV_PRIME = 1099511628211
MASK64 = (1 << 64) - 1

MAX_OPEN_FILES = 64
CAND_MODES = 7  # layout v5; candidate rows start with a 7-way one-hot mode
_MODE_COUNT = 7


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
    return dict(magic=magic.decode("ascii"), format_version=fmt, encode_version=enc,
                state_size=st, cand_size=ca, n_aux=naux, reserved=reserved)


def _header_from_file(f):
    return _parse_header(f.read(HEADER_BYTES))


def _iter_records(buf, header, base=HEADER_BYTES):
    """Yield decoded records from a bytes-like/mmap buffer.

    Order: n_cands, chosen, flags, t_ms, decision, game_id, result, aux, state_bytes,
    cands_bytes, policy_tuple, cand_wdl_tuple_or_None.
    """
    st, ca, na = header["state_size"], header["cand_size"], header["n_aux"]
    pre = REC_PRE_BYTES
    off = base
    n = len(buf)
    while off < n:
        if off + pre > n:
            raise AzDataError(f"truncated record header at {off}")
        n_cands, chosen, flags, t_ms, decision, game_id, result = REC_PRE.unpack_from(buf, off)
        off += pre
        nwdl = 3 * n_cands if (flags & FLAG_HAS_CAND_WDL) else 0
        need = 4 * na + 4 * st + 4 * n_cands * ca + 4 * n_cands + 4 * nwdl
        if off + need > n:
            raise AzDataError(f"truncated record at {off} (need {need} bytes)")
        aux = struct.unpack_from(f"<{na}f", buf, off) if na else ()
        off += 4 * na
        state = buf[off:off + 4 * st]
        off += 4 * st
        cands = buf[off:off + 4 * n_cands * ca]
        off += 4 * n_cands * ca
        policy = struct.unpack_from(f"<{n_cands}f", buf, off) if n_cands else ()
        off += 4 * n_cands
        if nwdl:
            cand_wdl = struct.unpack_from(f"<{3 * n_cands}f", buf, off)
            off += 4 * nwdl
        else:
            cand_wdl = None
        yield (n_cands, chosen, flags, t_ms, decision, game_id, result, aux,
               state, cands, policy, cand_wdl)


def check_file(path):
    """Header summary and FNV-1a 64-bit hash over decoded values in Rust `azdata.rs` order.

    Returns (header_dict, n_records, list_of_n_cands, hash_u64).
    """
    with open(path, "rb") as f:
        buf = f.read()
    hdr = _parse_header(buf)
    h = FNV_OFFSET

    def hv(b):
        nonlocal h
        for x in b:
            h = ((h ^ x) * FNV_PRIME) & MASK64

    for x in (hdr["format_version"], hdr["encode_version"], hdr["state_size"],
              hdr["cand_size"], hdr["n_aux"], hdr["reserved"]):
        hv(struct.pack("<I", x))
    counts = []
    nrec = 0
    for (n_cands, chosen, flags, t_ms, decision, game_id, result, aux,
         state, cands, policy, cand_wdl) in _iter_records(buf, hdr):
        for x in (n_cands, chosen, flags, t_ms, decision, game_id):
            hv(struct.pack("<I", x))
        hv(struct.pack("<i", result))
        for x in aux:
            hv(struct.pack("<f", x))
        hv(state)
        hv(cands)
        for x in policy:
            hv(struct.pack("<f", x))
        if cand_wdl is not None:
            for x in cand_wdl:
                hv(struct.pack("<f", x))
        counts.append(n_cands)
        nrec += 1
    return hdr, nrec, counts, h


def expand_paths(patterns):
    """Expand files, directories (all *.azd inside) and glob patterns, sorted, without duplicates."""
    if isinstance(patterns, (str, bytes, os.PathLike)):
        patterns = [patterns]
    out = []
    for p in patterns:
        p = os.fspath(p)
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


def _to_i32(x):
    x = int(x) & 0xFFFFFFFF
    return x - 0x100000000 if x >= 0x80000000 else x


# ---------------------------------------------------------------------- legacy small-set loader
def load(patterns, valid_only=False):
    """Load all records into numpy arrays (for small test sets; training uses AzDataset)."""
    paths = expand_paths(patterns)
    if not paths:
        raise AzDataError(f"no data files: {patterns}")
    header = None
    states, cands, policies, owners, cand_wdls = [], [], [], [], []
    n_cands_l, chosen_l, flags_l, t_l, dec_l, gid_l, res_l, aux_l = [], [], [], [], [], [], [], []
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
        for (n_cands, chosen, flags, t_ms, decision, game_id, result, aux,
             state_b, cands_b, policy, cand_wdl) in _iter_records(buf, hdr):
            if valid_only and not (flags & FLAG_LABEL_VALID):
                continue
            owner_idx = len(states)
            states.append(np.frombuffer(state_b, dtype="<f4").astype(np.float32, copy=True).reshape(st))
            cands.append(np.frombuffer(cands_b, dtype="<f4").astype(np.float32, copy=True).reshape(n_cands, ca))
            policies.append(np.asarray(policy, dtype=np.float32).reshape(n_cands))
            owners.append(np.full(n_cands, owner_idx, dtype=np.int64))
            if cand_wdl is None:
                cand_wdls.append(np.full((n_cands, 3), -1.0, dtype=np.float32))
            else:
                cand_wdls.append(np.asarray(cand_wdl, dtype=np.float32).reshape(n_cands, 3))
            n_cands_l.append(n_cands)
            chosen_l.append(chosen)
            flags_l.append(flags)
            t_l.append(t_ms)
            dec_l.append(decision)
            gid_l.append(game_id)
            res_l.append(result)
            aux_l.append(np.asarray(aux, dtype=np.float32).reshape(na))
    if header is None:
        raise AzDataError(f"no data files: {patterns}")
    N = len(states)
    M = int(sum(n_cands_l))
    state = np.stack(states).astype(np.float32, copy=False) if N else np.zeros((0, header["state_size"]), np.float32)
    cands = np.concatenate(cands).astype(np.float32, copy=False) if M else np.zeros((0, header["cand_size"]), np.float32)
    policy = np.concatenate(policies).astype(np.float32, copy=False) if M else np.zeros((0,), np.float32)
    owner = np.concatenate(owners).astype(np.int64, copy=False) if M else np.zeros((0,), np.int64)
    cand_wdl = np.concatenate(cand_wdls).astype(np.float32, copy=False) if M else np.zeros((0, 3), np.float32)
    aux = np.stack(aux_l).astype(np.float32, copy=False) if N else np.zeros((0, header["n_aux"]), np.float32)
    return dict(header=header, paths=paths,
                state=state, cands=cands, policy=policy, owner=owner, cand_wdl=cand_wdl,
                n_cands=np.asarray(n_cands_l, dtype=np.int64),
                chosen=np.asarray(chosen_l, dtype=np.int64),
                flags=np.asarray(flags_l, dtype=np.uint32),
                t_ms=np.asarray(t_l, dtype=np.int64),
                decision=np.asarray(dec_l, dtype=np.int64),
                game_id=np.asarray(gid_l, dtype=np.int64),
                result=np.asarray(res_l, dtype=np.int64),
                aux=aux)


# ---------------------------------------------------------------------- memory-safe dataset
class Batch(dict):
    """Dict of batch arrays with attribute access (`batch.state` == `batch['state']`)."""

    def __getattr__(self, name):
        try:
            return self[name]
        except KeyError as exc:
            raise AttributeError(name) from exc


class AzDataset:
    """Mmap + compact metadata indexed dataset (format v2).

    Metadata arrays (public): file_idx int32, offset int64 (payload start after the record
    prefix: aux begins there), n_cands int32, chosen int32, flags uint32, t_ms int32,
    decision int32, game_id int32, result int8, aux float32[N, n_aux].
    """

    def __init__(self, patterns, valid_only=False, max_open=MAX_OPEN_FILES, cache_states=False):
        self.patterns = patterns
        self.paths = expand_paths(patterns)
        if not self.paths:
            raise AzDataError(f"no data files: {patterns}")
        self.valid_only = bool(valid_only)
        self.max_open = max(1, int(max_open))
        self._state_cache = None
        self._lru = OrderedDict()
        # aliases for convenience/introspection; all refer to the same LRU cache
        self._cache = self._lru
        self._handles = self._lru
        # flat O(1) handle table when all files fit under max_open; LRU otherwise
        self._fast_handles = ([None] * len(self.paths)) if len(self.paths) <= self.max_open else None
        self._scan()
        if cache_states:
            self.enable_state_cache()

    # -- scan headers/records once and fill exact-sized compact metadata arrays
    def _scan(self):
        paths = self.paths
        header = None
        per_file = []
        for fi, p in enumerate(paths):
            with open(p, "rb") as f:
                size = os.fstat(f.fileno()).st_size
                if size < HEADER_BYTES:
                    raise AzDataError(f"{p}: truncated header")
                hdr = _parse_header(f.read(HEADER_BYTES))
                if header is None:
                    header = hdr
                else:
                    k0 = (header["encode_version"], header["state_size"], header["cand_size"], header["n_aux"])
                    k1 = (hdr["encode_version"], hdr["state_size"], hdr["cand_size"], hdr["n_aux"])
                    if k1 != k0:
                        raise AzDataError(f"{p}: layout differs from {paths[0]}")
                st, ca, na = hdr["state_size"], hdr["cand_size"], hdr["n_aux"]
                f_off, f_nc, f_chosen, f_flags = [], [], [], []
                f_t, f_dec, f_gid, f_res, f_aux = [], [], [], [], []
                mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
                try:
                    off = HEADER_BYTES
                    while off < size:
                        if off + REC_PRE_BYTES > size:
                            raise AzDataError(f"{p}: truncated record header at {off}")
                        rec_start = off
                        n_cands, chosen, flags, t_ms, decision, game_id, result = REC_PRE.unpack_from(mm, off)
                        off += REC_PRE_BYTES
                        need = 4 * na + 4 * st + 4 * n_cands * ca + 4 * n_cands
                        if flags & FLAG_HAS_CAND_WDL:
                            need += 12 * n_cands
                        if off + need > size:
                            raise AzDataError(f"{p}: truncated record at {rec_start} (need {need} bytes)")
                        payload = off
                        off += need
                        if self.valid_only and not (flags & FLAG_LABEL_VALID):
                            continue
                        f_off.append(payload)
                        f_nc.append(n_cands)
                        f_chosen.append(_to_i32(chosen))
                        f_flags.append(flags)
                        f_t.append(_to_i32(t_ms))
                        f_dec.append(_to_i32(decision))
                        f_gid.append(_to_i32(game_id))
                        f_res.append(result)
                        if na:
                            f_aux.append(np.frombuffer(mm, dtype="<f4", count=na, offset=payload).copy())
                    if off != size:
                        raise AzDataError(f"{p}: trailing data at {off}")
                finally:
                    mm.close()
                kept = len(f_nc)
                a_off = np.asarray(f_off, dtype=np.int64)
                a_nc = np.asarray(f_nc, dtype=np.int32)
                a_chosen = np.asarray(f_chosen, dtype=np.int32)
                a_flags = np.asarray(f_flags, dtype=np.uint32)
                a_t = np.asarray(f_t, dtype=np.int32)
                a_dec = np.asarray(f_dec, dtype=np.int32)
                a_gid = np.asarray(f_gid, dtype=np.int32)
                a_res = np.asarray(f_res, dtype=np.int8)
                if na:
                    a_aux = (np.stack(f_aux).astype(np.float32, copy=False) if kept
                             else np.zeros((0, na), dtype=np.float32))
                else:
                    a_aux = np.zeros((kept, 0), dtype=np.float32)
                per_file.append((np.full(kept, fi, dtype=np.int32), kept, a_off, a_nc,
                                 a_chosen, a_flags, a_t, a_dec, a_gid, a_res, a_aux))

        self.header = header
        self.state_size = int(header["state_size"])
        self.cand_size = int(header["cand_size"])
        self.n_aux = int(header["n_aux"])
        na = self.n_aux
        total = int(sum(pf[1] for pf in per_file))

        def _cat(field, dtype):
            parts = [pf[field] for pf in per_file if pf[1]]
            if not parts:
                return np.zeros((total,), dtype=dtype)
            return np.concatenate(parts).astype(dtype, copy=False)

        self.file_idx = _cat(0, np.int32)
        self.offset = _cat(2, np.int64)
        self.n_cands = _cat(3, np.int32)
        self.chosen = _cat(4, np.int32)
        self.flags = _cat(5, np.uint32)
        self.t_ms = _cat(6, np.int32)
        self.decision = _cat(7, np.int32)
        self.game_id = _cat(8, np.int32)
        self.result = _cat(9, np.int8)
        if na:
            aux_parts = [pf[10] for pf in per_file if pf[1]]
            self.aux = (np.concatenate(aux_parts, axis=0) if aux_parts
                        else np.zeros((total, na), dtype=np.float32))
        else:
            self.aux = np.zeros((total, na), dtype=np.float32)

    # -- lifecycle / LRU handles
    def __len__(self):
        return int(self.n_cands.shape[0])

    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc, tb):
        self.close()
        return False

    @staticmethod
    def _close_pair(pair):
        f, mm = pair
        try:
            mm.close()
        except Exception:
            pass
        try:
            f.close()
        except Exception:
            pass

    def state_cache_bytes(self):
        """Bytes needed to hold all `state` rows as float32 in RAM."""
        return int(len(self) * self.state_size * 4)

    def enable_state_cache(self):
        """Read all state rows sequentially by file into one contiguous float32 array (idempotent)."""
        if self._state_cache is not None:
            return
        N = len(self)
        st = self.state_size
        cache = np.empty((N, st), dtype=np.float32)
        if N and st:
            base = 4 * self.n_aux
            start = 0
            while start < N:
                fi = int(self.file_idx[start])
                end = start + 1
                while end < N and int(self.file_idx[end]) == fi:
                    end += 1
                _, mm = self._get_handle(fi)
                for k in range(start, end):
                    so = int(self.offset[k]) + base
                    cache[k] = np.frombuffer(mm, dtype="<f4", count=st, offset=so)
                start = end
        self._state_cache = cache

    def close(self):
        fh = getattr(self, "_fast_handles", None)
        if fh is not None:
            for i, pair in enumerate(fh):
                if pair is not None:
                    self._close_pair(pair)
                    fh[i] = None
        for pair in list(self._lru.values()):
            self._close_pair(pair)
        self._lru.clear()

    def __del__(self):
        try:
            self.close()
        except Exception:
            pass

    def _get_handle(self, fi):
        fh = getattr(self, "_fast_handles", None)
        if fh is not None:
            pair = fh[fi]
            if pair is not None:
                return pair
            f = open(self.paths[fi], "rb")
            try:
                mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
            except Exception:
                f.close()
                raise
            pair = (f, mm)
            fh[fi] = pair
            return pair
        pair = self._lru.get(fi)
        if pair is not None:
            self._lru.move_to_end(fi)
            return pair
        while len(self._lru) >= self.max_open:
            _, old = self._lru.popitem(last=False)
            self._close_pair(old)
        f = open(self.paths[fi], "rb")
        try:
            mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
        except Exception:
            f.close()
            raise
        pair = (f, mm)
        self._lru[fi] = pair
        return pair

    # -- batch fetch
    def fetch_batch(self, indices, state_only=False):
        """Read a batch of record indices; returns a dict/Batch of numpy arrays.

        Keys: state [B, STATE], cands [M, CAND], owner [M] (local 0..B-1), policy [M],
        cand_wdl [M, 3] (-1 where no FLAG_HAS_CAND_WDL), chosen_row [B] (batch row in 0..M,
        or -1), flags [B], result [B], aux [B, n_aux], game_id [B].

        With state_only=True only `state` is read; candidate arrays are empty and chosen_row
        is all -1.
        """
        idx = np.asarray(indices, dtype=np.int64).reshape(-1)
        N = len(self)
        if idx.size and (int(idx.min()) < 0 or int(idx.max()) >= N):
            raise IndexError(f"record index out of range 0..{N - 1}")
        B = int(idx.size)
        st_sz, ca_sz, na = self.state_size, self.cand_size, self.n_aux
        if B == 0:
            return Batch(
                state=np.zeros((0, st_sz), dtype=np.float32),
                cands=np.zeros((0, ca_sz), dtype=np.float32),
                owner=np.zeros((0,), dtype=np.int64),
                policy=np.zeros((0,), dtype=np.float32),
                cand_wdl=np.zeros((0, 3), dtype=np.float32),
                chosen_row=np.zeros((0,), dtype=np.int64),
                flags=np.zeros((0,), dtype=np.uint32),
                result=np.zeros((0,), dtype=np.int8),
                aux=np.zeros((0, na), dtype=np.float32),
                game_id=np.zeros((0,), dtype=np.int32),
            )
        flags = self.flags[idx].copy()
        result = self.result[idx].copy()
        aux = self.aux[idx].copy()
        game_id = self.game_id[idx].copy()
        cache = self._state_cache
        base = 4 * na

        if state_only:
            if cache is not None:
                state = cache[idx]
            else:
                state = np.empty((B, st_sz), dtype=np.float32)
                if st_sz:
                    for b in range(B):
                        i = int(idx[b])
                        _, mm = self._get_handle(int(self.file_idx[i]))
                        state[b] = np.frombuffer(
                            mm, dtype="<f4", count=st_sz,
                            offset=int(self.offset[i]) + base)
            return Batch(
                state=state,
                cands=np.zeros((0, ca_sz), dtype=np.float32),
                owner=np.zeros((0,), dtype=np.int64),
                policy=np.zeros((0,), dtype=np.float32),
                cand_wdl=np.zeros((0, 3), dtype=np.float32),
                chosen_row=np.full((B,), -1, dtype=np.int64),
                flags=flags, result=result, aux=aux, game_id=game_id,
            )

        n_cands_b = self.n_cands[idx].astype(np.int64)
        M = int(n_cands_b.sum())
        if cache is not None:
            state = cache[idx]
        else:
            state = np.empty((B, st_sz), dtype=np.float32)
            if st_sz:
                for b in range(B):
                    i = int(idx[b])
                    _, mm = self._get_handle(int(self.file_idx[i]))
                    state[b] = np.frombuffer(
                        mm, dtype="<f4", count=st_sz,
                        offset=int(self.offset[i]) + base)
        cands = np.empty((M, ca_sz), dtype=np.float32)
        policy = np.empty((M,), dtype=np.float32)
        cand_wdl = np.full((M, 3), -1.0, dtype=np.float32)
        owner = np.repeat(np.arange(B, dtype=np.int64), n_cands_b)
        chosen_row = np.full((B,), -1, dtype=np.int64)

        row = 0
        for b in range(B):
            nc = int(n_cands_b[b])
            if nc > 0:
                i = int(idx[b])
                _, mm = self._get_handle(int(self.file_idx[i]))
                so = int(self.offset[i]) + base
                ch = int(self.chosen[i])
                if 0 <= ch < nc:
                    chosen_row[b] = row + ch
                co = so + 4 * st_sz
                if ca_sz:
                    cands[row:row + nc] = np.frombuffer(
                        mm, dtype="<f4", count=nc * ca_sz, offset=co).reshape(nc, ca_sz)
                po = co + 4 * nc * ca_sz
                policy[row:row + nc] = np.frombuffer(mm, dtype="<f4", count=nc, offset=po)
                if int(flags[b]) & FLAG_HAS_CAND_WDL:
                    wo = po + 4 * nc
                    cand_wdl[row:row + nc] = np.frombuffer(
                        mm, dtype="<f4", count=3 * nc, offset=wo).reshape(nc, 3)
            row += nc
        return Batch(state=state, cands=cands, owner=owner, policy=policy,
                     cand_wdl=cand_wdl, chosen_row=chosen_row, flags=flags,
                     result=result, aux=aux, game_id=game_id)


def open_dataset(patterns, valid_only=True, **kwargs):
    """Open an mmap-backed AzDataset (valid_only=True keeps only FLAG_LABEL_VALID records)."""
    return AzDataset(patterns, valid_only=valid_only, **kwargs)


# ---------------------------------------------------------------------- CLI
def summarize(paths, out=None):
    out = out or sys.stdout
    with open_dataset(paths, valid_only=False) as ds:
        N = len(ds)
        files = len(ds.paths)
        if N == 0:
            print(f"files {files} unique_games 0 records 0 valid 0 state_only 0 wake 0 forced 0 fork 0", file=out)
            print("W/D/L share 0.0000/0.0000/0.0000", file=out)
            print("censored_20s share 0.0000", file=out)
            print("candidates min 0 mean 0.000 max 0 rows 0", file=out)
            print("candidate_modes " + " ".join(f"{k}=0" for k in range(_MODE_COUNT)), file=out)
            return
        flags = ds.flags.astype(np.uint64)
        valid = int(np.sum((flags & FLAG_LABEL_VALID) != 0))
        state_only = int(np.sum(ds.n_cands == 0))
        wake = int(np.sum((flags & FLAG_WAKE) != 0))
        forced = int(np.sum((flags & FLAG_FORCED) != 0))
        fork = int(np.sum((flags & FLAG_HAS_CAND_WDL) != 0))
        cens20 = int(np.sum((flags & FLAG_CENSORED_20S) != 0))
        res = ds.result.astype(np.int64)
        win = int(np.sum(res > 0))
        draw = int(np.sum(res == 0))
        loss = int(np.sum(res < 0))
        nc = ds.n_cands.astype(np.int64)
        mode_counts = np.zeros(_MODE_COUNT, dtype=np.int64)
        rows_total = 0
        chunk = 4096
        for start in range(0, N, chunk):
            idx = np.arange(start, min(N, start + chunk), dtype=np.int64)
            batch = ds.fetch_batch(idx)
            cands = batch["cands"]
            if cands.shape[0]:
                rows_total += int(cands.shape[0])
                modes = np.argmax(cands[:, :_MODE_COUNT], axis=1)
                mode_counts += np.bincount(modes, minlength=_MODE_COUNT)
        print(f"files {files} unique_games {int(np.unique(ds.game_id).size)}", file=out)
        print(f"records {N} valid {valid} state_only {state_only} wake {wake} forced {forced} fork {fork}", file=out)
        print(f"W/D/L share {win / N:.4f}/{draw / N:.4f}/{loss / N:.4f} "
              f"(win {win} draw {draw} loss {loss})", file=out)
        print(f"censored_20s share {cens20 / N:.4f} ({cens20} records)", file=out)
        print(f"candidates min {int(nc.min())} mean {float(nc.mean()):.3f} max {int(nc.max())} rows {rows_total}", file=out)
        print("candidate_modes " + " ".join(f"{k}={int(v)}" for k, v in enumerate(mode_counts)), file=out)


def main(argv):
    if not argv:
        print(__doc__)
        return 0
    if argv[0] == "--check":
        if len(argv) != 2:
            print("usage: az_data.py --check <file.azd>", file=sys.stderr)
            return 2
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
    summarize(argv)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
