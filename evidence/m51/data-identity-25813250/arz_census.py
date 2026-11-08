#!/usr/bin/env python3
"""Independent ARZ v3 metadata census. Does not decompress/read record payloads."""
import hashlib, json, mmap, os, struct, sys
from datetime import datetime, timezone
from pathlib import Path

GAME = Path('/Users/mycsina/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn')
STEAMAPPS = GAME.parent.parent
ARZ = [
    ('base', GAME / 'database/database.arz'),
    ('GDX1', GAME / 'gdx1/database/GDX1.arz'),
    ('GDX2', GAME / 'gdx2/database/GDX2.arz'),
    ('GDX3', GAME / 'gdx3/database/GDX3.arz'),
]
IDENTITY_FILES = [GAME / 'Grim Dawn.exe', GAME / 'Game.dll'] + [p for _, p in ARZ]
MANIFEST = STEAMAPPS / 'appmanifest_219990.acf'

def u16(buf, p): return struct.unpack_from('<H', buf, p)[0]
def u32(buf, p): return struct.unpack_from('<I', buf, p)[0]
def read_lp(buf, p, end):
    if p + 4 > end: raise ValueError(f'truncated string length at {p}')
    n = u32(buf, p); p += 4
    if p + n > end: raise ValueError(f'string overruns table at {p}: len={n} end={end}')
    return bytes(buf[p:p+n]), p+n

def sha256(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for b in iter(lambda: f.read(4 * 1024 * 1024), b''): h.update(b)
    return h.hexdigest()

def file_receipt(path):
    s = path.stat()
    return {'path': str(path), 'size_bytes': s.st_size,
            'mtime_utc': datetime.fromtimestamp(s.st_mtime, timezone.utc).isoformat(),
            'sha256': sha256(path)}

def census(label, path):
    with path.open('rb') as f:
        size = os.fstat(f.fileno()).st_size
        if size < 24: raise ValueError(f'{path}: file too short: {size}')
        with mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as b:
            unknown, version = u16(b, 0), u16(b, 2)
            rec_start, reserved, rec_count, str_start, str_size = struct.unpack_from('<IIIII', b, 4)
            if unknown != 2 or version != 3:
                raise ValueError(f'{path}: unsupported header unknown={unknown} version={version}')
            if str_start + str_size > size: raise ValueError(f'{path}: string table past EOF')
            if rec_start > size: raise ValueError(f'{path}: record table past EOF')
            # Decode only string and record table metadata. Never touch record payload bytes.
            strings = []
            p, end = str_start, str_start + str_size
            while p < end:
                if p + 4 > end: raise ValueError(f'{path}: truncated string-block header at {p}')
                count = u32(b, p); p += 4
                if count > (end-p)//4: raise ValueError(f'{path}: string block count impossible at {p}: {count}')
                for _ in range(count):
                    raw, p = read_lp(b, p, end)
                    strings.append(raw)
            if p != end: raise ValueError(f'{path}: string-table cursor mismatch {p} != {end}')
            if rec_count > (size-rec_start)//28:
                raise ValueError(f'{path}: record count cannot fit table: {rec_count}')
            paths = set(); p = rec_start
            for i in range(rec_count):
                if p + 4 > size: raise ValueError(f'{path}: record {i} path index truncated')
                path_idx = u32(b,p); p += 4
                typ, p = read_lp(b,p,size)
                if len(typ)>1024: raise ValueError(f'{path}: implausible type string length {len(typ)}')
                if p + 20 > size: raise ValueError(f'{path}: record {i} metadata truncated')
                offset, comp, uncomp = struct.unpack_from('<III',b,p); p += 20
                if path_idx >= len(strings): raise ValueError(f'{path}: path index {path_idx} out of strings {len(strings)}')
                if 24 + offset + comp > size:
                    raise ValueError(f'{path}: record {i} declares payload beyond file (not read): offset={offset} comp={comp}')
                paths.add(strings[path_idx])
            return {'label':label, 'path':str(path), 'size_bytes':size,
                    'header':{'unknown_u16':unknown,'version_u16':version,
                              'record_table_start_u32':rec_start,'opaque_u32_at_offset_8':reserved,
                              'record_count_u32':rec_count,'string_table_start_u32':str_start,
                              'string_table_size_u32':str_size},
                    'record_count':rec_count,'string_count':len(strings),
                    'distinct_record_paths_exact_bytes':len(paths),
                    'record_table_end_offset':p,
                    'table_metadata_bounds_checked':True,
                    '_paths':paths}

def main():
    manifest = MANIFEST.read_text(errors='replace')
    buildid = None
    for line in manifest.splitlines():
        if '"buildid"' in line:
            buildid = line.split('"')[-2]; break
    receipts = [file_receipt(p) for p in [MANIFEST, *IDENTITY_FILES]]
    rows=[]; merged=set(); per_archive_paths={}
    for label,path in ARZ:
        row=census(label,path); paths=row.pop('_paths')
        merged.update(paths); per_archive_paths[label]=paths; rows.append(row)
    overlaps={}
    names=[x[0] for x in ARZ]
    for i,a in enumerate(names):
        for b in names[i+1:]: overlaps[f'{a}∩{b}']=len(per_archive_paths[a]&per_archive_paths[b])
    result={
      'method':'Independent Python standard-library mmap reader; parses fixed 24-byte ARZ header, length-prefixed string-table blocks, and record-table entries only. It validates path indices and declared payload bounds but does not read/decompress record payloads or call gd-data/gdmm code.',
      'steam_appid':'219990','steam_buildid':buildid,
      'game_directory':str(GAME),
      'archive_set':'base + GDX1 + GDX2 + GDX3, selected by product-supported expansion locations; survivalmode and mods excluded.',
      'archives':rows,
      'merged_distinct_record_paths_exact_bytes':len(merged),
      'pairwise_archive_path_overlaps':overlaps,
      'identity_receipts':receipts,
      'limitations':['Metadata census only: counts, path-table identities, archive byte identity, and Steam manifest build ID do not establish that records decompress, parse into gdmm models, load in-game, or implement valid game mechanics.', 'The merged path union is exact byte-string equality; no case normalization, expansion precedence, duplicate-resolution rule, or runtime load semantics are inferred.', 'Steam appmanifest build ID identifies the installed Steam depot state reported by the manifest; it is not a live game process/build verification.']
    }
    print(json.dumps(result,indent=2,ensure_ascii=False))
if __name__=='__main__': main()
