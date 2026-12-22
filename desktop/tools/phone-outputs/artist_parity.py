# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""The two folders of lj-smart's text_artist_knowledge_pack_parity test, made from invented data with
this repository's own Python builders (tools/research), which write the assets the app ships.

    python3 artist_parity.py OUT

writes OUT/pack (ARTIST_PACK_PARITY) and OUT/adapter (ARTIST_ADAPTER_PARITY). Needs numpy; about
70 KB, the same bytes on every run with one numpy version. The expected vectors come from the
builder's side: the codebook rows put together here, and the exporter's own forward pass.
"""
import subprocess
import sys
from pathlib import Path

RESEARCH = Path(__file__).resolve().parents[3] / "tools" / "research"
sys.path.insert(0, str(RESEARCH))
import numpy as np
from build_artist_knowledge import pack_records
from compact_knowledge_pack import CONFIDENT, write_v3
from pack_music_entities import normalize

DIM, SUBSPACES, CENTROIDS = 32, 4, 16
ENTITIES = 1300  # more than two of the running counts' blocks of 512 ids
SPECIFIC_KEY_SIZE = 3  # a single word that names more entities than this says nothing (ArtistKnowledgePack)

FIRST = ["North", "Silver", "Ёлка", "Тихий", "Señor", "Bright", "Paper", "Żółty", "Glass", "Ōkami", "Blue", "Nine"]
SECOND = ["Harbour", "Lanterns", "Берег", "Machine", "Orchard", "Señales", "& the Rivers", "Mirror", "Ветер", "Static"]


def main() -> None:
    out = Path(sys.argv[1])
    rng = np.random.default_rng(20261222)
    names = []
    for i in range(ENTITIES):
        name = FIRST[i % len(FIRST)]
        if i % 5:
            name += " " + SECOND[(i // 7) % len(SECOND)]
        names.append(f"{name} {i}" if i % 3 else f"{name}{i}")
    described = [i for i in range(ENTITIES) if i % 11]  # the others have no record at all
    codes = rng.integers(0, CENTROIDS, (len(described), SUBSPACES)).astype(np.uint8)
    attributes = {
        normalize(name): {"languages": ["en", "ru"][: i % 3], "decades": [1970 + i % 6 * 10], "confidence": (i * 37 % 100) / 100}
        for i, name in enumerate(names)
    }
    records = pack_records(names, described, codes, attributes)
    present = records[:, SUBSPACES + 5] >= CONFIDENT
    kept = records[present]
    books = rng.normal(0, 1, (SUBSPACES, CENTROIDS, DIM // SUBSPACES)).astype(np.float16)
    pack = out / "pack"
    pack.mkdir(parents=True, exist_ok=True)
    write_v3(pack / "artist_knowledge.bin", DIM, books, present, kept[:, :SUBSPACES],
             kept[:, SUBSPACES:SUBSPACES + 2].copy().view("<u2").ravel(), kept[:, SUBSPACES + 2], kept[:, SUBSPACES + 4])

    def expected(name, ids):
        confident = [e for e in ids if present[e]]
        own = [e for e in confident if normalize(names[e]) == normalize(name)]
        if own:
            entity = own[0]
        elif confident and (" " in normalize(name) or len(ids) <= SPECIFIC_KEY_SIZE):
            entity = confident[0]
        else:
            return ""
        vector = np.concatenate([books[j, records[entity, j]] for j in range(SUBSPACES)]).astype(np.float64)
        return ",".join(f"{v:.7g}" for v in vector / np.linalg.norm(vector))

    cases = []
    for i in rng.choice(ENTITIES, 60, replace=False):
        others = sorted({int(i), *map(int, rng.choice(ENTITIES, int(rng.integers(0, 6)), replace=False))})
        cases.append((names[i], others))  # its own name, first or not
        cases.append(("Somebody Else", others))  # several words
        cases.append(("Somebody", others))  # one word: only a short list counts
    cases += [("Nobody", []), ("The Last One", [ENTITIES - 1]), (names[0], [0])]
    rows = [(name, ids, expected(name, ids)) for name, ids in cases]
    assert any(not r[2] and any(present[e] for e in r[1]) for r in rows), "no case of the single-word rule"
    (pack / "cases.tsv").write_text(
        "".join(f"{name}\t{','.join(map(str, ids))}\t{vector}\n" for name, ids, vector in rows), encoding="utf-8")
    print(f"{len(rows)} pack cases, {sum(bool(r[2]) for r in rows)} with a descriptor")

    adapter = out / "adapter"
    subprocess.run([sys.executable, str(RESEARCH / "export_artist_adapter.py"), "random:32x64",
                    str(adapter / "artist_adapter.bin"), "--parity", str(adapter)], check=True)


if __name__ == "__main__":
    main()
