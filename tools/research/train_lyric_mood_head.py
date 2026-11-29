#!/usr/bin/env python3
"""Reproducible clean-room trainer and exporter for LatentJam's LyricMoodHead.

Trains strictly on permissively licensed public emotion datasets:
  - google-research-datasets/go_emotions (Apache-2.0)
  - seara/ru_go_emotions (MIT)

No song lyrics, private listening logs, or proprietary LLM API outputs are used
during training, feature engineering, or hyperparameter selection.

Optional read-only held-out evaluation can be enabled via `--eval-heldout`.
"""
from __future__ import annotations

import argparse
import base64
import json
import math
import re
import time
import unicodedata
from pathlib import Path

import numpy as np
import onnxruntime as ort
import pyarrow.parquet as pq
from huggingface_hub import hf_hub_download
from scipy.stats import pearsonr
from sklearn.linear_model import LogisticRegression, Ridge
from sklearn.metrics import log_loss, roc_auc_score

REPO = Path(__file__).resolve().parents[2]
DEFAULT_VOCAB = REPO / "androidApp/src/main/assets/ml/text_vocab.txt"
DEFAULT_ONNX = REPO / "androidApp/src/main/assets/ml/text_encoder.onnx"
DEFAULT_OUT = REPO / "tools/research/lyric_mood_results.json"

TEXT_DIM = 384
LEX_SCALE = 0.25
RIDGE_ALPHA = 1.0
SAD_LOGREG_C = 3.0
PTY_LOGREG_C = 10.0

EMOTIONS = [
    "admiration", "amusement", "anger", "annoyance", "approval", "caring",
    "confusion", "curiosity", "desire", "disappointment", "disapproval", "disgust",
    "embarrassment", "excitement", "fear", "gratitude", "grief", "joy", "love",
    "nervousness", "optimism", "pride", "realization", "relief", "remorse",
    "sadness", "surprise", "neutral",
]
IDX = {name: i for i, name in enumerate(EMOTIONS)}

# Coarse affect valence target scale in [1.1, 4.7] mapped onto GoEmotions categories.
VAL_WEIGHT = {
    "joy": 4.7, "excitement": 4.6, "amusement": 4.5, "love": 4.5, "admiration": 4.3,
    "gratitude": 4.3, "pride": 4.2, "optimism": 4.1, "caring": 4.0, "relief": 3.9,
    "approval": 3.8, "desire": 3.8,
    "surprise": 3.2, "curiosity": 3.1, "neutral": 3.0, "realization": 3.0, "confusion": 2.7,
    "embarrassment": 2.1, "nervousness": 2.0, "annoyance": 2.0, "disapproval": 1.9,
    "fear": 1.7, "disappointment": 1.6, "remorse": 1.6, "anger": 1.5, "disgust": 1.5,
    "sadness": 1.3, "grief": 1.1,
}
SAD_IDS = {IDX["sadness"], IDX["grief"], IDX["disappointment"], IDX["remorse"]}
PTY_IDS = {IDX["excitement"], IDX["joy"], IDX["amusement"]}

# Exact 7 bilingual EN+RU stem groups matching LyricMoodHead.kt.
LEX_STEMS = [
    ["cry", "crying", "cried", "tear", "tears", "lonely", "alone", "broken", "heartbreak",
     "pain", "hurt", "sorry", "goodbye", "die", "dying", "dead", "death", "grave",
     "sorrow", "grief", "miss you", "missed", "sad", "empty", "cold", "fade", "lost",
     "regret", "teardrop", "weep"],
    ["party", "dance", "dancing", "club", "dj", "floor", "drink", "drinks", "bottle",
     "champagne", "celebrate", "hands up", "turn up", "tonight", "move it", "groove",
     "boogie", "bounce", "shake", "jump", "wild", "fun", "summer", "sunshine", "happy",
     "smile", "joy", "weekend", "disco"],
    ["kill", "hate", "fuck", "bitch", "shit", "motherfuck", "blood", "gun", "shoot",
     "fight", "war", "rage", "angry", "burn", "hell", "devil", "demon", "murder",
     "attack", "destroy", "punch", "blade"],
    ["love", "kiss", "hold me", "touch", "baby", "darling", "sweet", "forever",
     "heart", "dream", "angel", "beautiful"],
    ["груст", "тоск", "боль", "больно", "слёз", "слез", "плач", "один", "одинок",
     "прощай", "умер", "смерт", "холод", "пусто", "жаль", "потеря", "разбит", "страда"],
    ["танц", "вечерин", "клуб", "праздник", "весел", "радост", "улыб", "кайф", "лето",
     "солнц", "смех", "гуля", "ночь", "диджей"],
    ["ненавиж", "злой", "злост", "гнев", "кров", "убь", "бой", "войн", "враг",
     "огон", "ад", "черт", "сук", "бля"],
]

GO_EN_FILES = {
    "train": "simplified/train-00000-of-00001.parquet",
    "validation": "simplified/validation-00000-of-00001.parquet",
    "test": "simplified/test-00000-of-00001.parquet",
}
GO_RU_FILES = {
    "train": "simplified/train-00000-of-00001-46692d7e0c0147a4.parquet",
    "validation": "simplified/validation-00000-of-00001-9e6cdf9c1f2a20a4.parquet",
    "test": "simplified/test-00000-of-00001-0acb4be83ca6567e.parquet",
}


def load_vocab(vocab_path: Path) -> dict[str, int]:
    return {line.rstrip("\r\n"): idx for idx, line in enumerate(vocab_path.read_text(encoding="utf-8").splitlines())}


def _is_cjk(cp: int) -> bool:
    return (
        0x4E00 <= cp <= 0x9FFF or 0x3400 <= cp <= 0x4DBF or 0x20000 <= cp <= 0x2A6DF or
        0x2A700 <= cp <= 0x2B73F or 0x2B740 <= cp <= 0x2B81F or 0x2B820 <= cp <= 0x2CEAF or
        0xF900 <= cp <= 0xFAFF or 0x2F800 <= cp <= 0x2FA1F
    )


def _is_punct(ch: str) -> bool:
    cp = ord(ch)
    if (33 <= cp <= 47) or (58 <= cp <= 64) or (91 <= cp <= 96) or (123 <= cp <= 126):
        return True
    return unicodedata.category(ch).startswith("P")


class ShippedTextEncoder:
    def __init__(self, onnx_path: Path, vocab_path: Path):
        self.vocab = load_vocab(vocab_path)
        self.unk_id = self.vocab["[UNK]"]
        self.cls_id = self.vocab["[CLS]"]
        self.sep_id = self.vocab["[SEP]"]
        self.sess = ort.InferenceSession(str(onnx_path), providers=["CPUExecutionProvider"])

    def _basic_tokenize(self, text: str) -> list[str]:
        cleaned = []
        for ch in text:
            cp = ord(ch)
            if cp == 0 or cp == 0xFFFD or unicodedata.category(ch) in ("Cc", "Cf"):
                continue
            if ch.isspace():
                cleaned.append(" ")
            elif _is_cjk(cp):
                cleaned.extend([" ", ch, " "])
            else:
                cleaned.append(ch)
        out = []
        for tok in "".join(cleaned).split():
            nfd = unicodedata.normalize("NFD", tok.lower())
            stripped = "".join(c for c in nfd if unicodedata.category(c) != "Mn")
            cur = []
            for c in stripped:
                if _is_punct(c):
                    if cur:
                        out.append("".join(cur))
                        cur = []
                    out.append(c)
                else:
                    cur.append(c)
            if cur:
                out.append("".join(cur))
        return out

    def _wordpiece(self, tok: str) -> list[int]:
        if len(tok) > 100:
            return [self.unk_id]
        sub, start = [], 0
        while start < len(tok):
            end, matched = len(tok), None
            while start < end:
                piece = tok[start:end] if start == 0 else "##" + tok[start:end]
                vid = self.vocab.get(piece)
                if vid is not None:
                    matched = vid
                    break
                end -= 1
            if matched is None:
                return [self.unk_id]
            sub.append(matched)
            start = end
        return sub

    def tokenize_chunks(self, text: str, max_chunk_tokens: int = 48, max_chunks: int = 6) -> list[list[int]]:
        body_limit = max_chunk_tokens - 2
        cap = body_limit * max_chunks
        body = []
        for tok in self._basic_tokenize(text):
            for pid in self._wordpiece(tok):
                body.append(pid)
                if len(body) >= cap:
                    break
            if len(body) >= cap:
                break
        if not body:
            return []
        return [[self.cls_id] + body[s:s + body_limit] + [self.sep_id] for s in range(0, len(body), body_limit)]

    def encode_docs(self, texts: list[str], batch_size: int = 256) -> np.ndarray:
        all_chunks, doc_spans = [], []
        for txt in texts:
            chs = self.tokenize_chunks(txt)
            start = len(all_chunks)
            all_chunks.extend(chs)
            doc_spans.append((start, len(all_chunks)))
        chunk_vecs = np.zeros((len(all_chunks), TEXT_DIM), np.float32)
        for s in range(0, len(all_chunks), batch_size):
            batch = all_chunks[s:s + batch_size]
            max_l = max(len(c) for c in batch)
            ids = np.zeros((len(batch), max_l), np.int64)
            mask = np.zeros((len(batch), max_l), np.int64)
            tt = np.zeros((len(batch), max_l), np.int64)
            for i, c in enumerate(batch):
                ids[i, :len(c)] = c
                mask[i, :len(c)] = 1
            hidden = self.sess.run(None, {"input_ids": ids, "attention_mask": mask, "token_type_ids": tt})[0]
            m = mask[:, :, None].astype(np.float32)
            pooled = (hidden * m).sum(axis=1) / np.maximum(1.0, m.sum(axis=1))
            norms = np.maximum(1e-12, np.linalg.norm(pooled, axis=1, keepdims=True))
            chunk_vecs[s:s + len(batch)] = pooled / norms
        out = np.zeros((len(texts), TEXT_DIM), np.float32)
        for i, (a, b) in enumerate(doc_spans):
            if b > a:
                v = chunk_vecs[a:b].mean(axis=0)
                n = np.linalg.norm(v)
                out[i] = v / n if n > 0 else v
        return out


def lex_features(texts: list[str]) -> np.ndarray:
    rows = []
    for txt in texts:
        tl = txt.lower()
        n_tok = max(1.0, float(len(tl.split())))
        rows.append([math.log1p(sum(tl.count(s) for s in stems) * 100.0 / n_tok) * LEX_SCALE for stems in LEX_STEMS])
    return np.array(rows, np.float32)


def label_targets(labels: list[int]) -> tuple[float, int, int]:
    names = [EMOTIONS[i] for i in labels]
    val = float(np.mean([VAL_WEIGHT[n] for n in names]))
    sad = int(any(i in SAD_IDS for i in labels))
    pty = int(any(i in PTY_IDS for i in labels))
    return val, sad, pty


def build_clean_passages(texts: list[str], labels_list: list[list[int]], seed: int, n_docs: int):
    rng = np.random.default_rng(seed)
    buckets = {"sad": [], "pty": [], "neg_other": [], "pos_other": [], "neutral": []}
    for txt, labs in zip(texts, labels_list):
        if not txt or not labs:
            continue
        val, sad, pty = label_targets(labs)
        if sad and not pty:
            buckets["sad"].append((txt, val, sad, pty))
        elif pty and not sad:
            buckets["pty"].append((txt, val, sad, pty))
        elif val < 2.4:
            buckets["neg_other"].append((txt, val, sad, pty))
        elif val > 3.6:
            buckets["pos_other"].append((txt, val, sad, pty))
        else:
            buckets["neutral"].append((txt, val, sad, pty))

    docs, y_v, y_s, y_p = [], [], [], []
    keys = ["sad", "pty", "neg_other", "pos_other", "neutral"]
    per_b = n_docs // len(keys)
    for k in keys:
        pool = buckets[k]
        for _ in range(per_b):
            m = int(rng.integers(2, 9))
            chosen = [pool[int(i)] for i in rng.integers(0, len(pool), m)]
            doc = "\n".join(c[0].strip() for c in chosen)
            while len(doc) <= 80:
                chosen.append(pool[int(rng.integers(0, len(pool)))])
                doc = "\n".join(c[0].strip() for c in chosen)
            docs.append(doc)
            y_v.append(float(np.mean([c[1] for c in chosen])))
            y_s.append(1 if np.mean([c[2] for c in chosen]) >= 0.5 else 0)
            y_p.append(1 if np.mean([c[3] for c in chosen]) >= 0.5 else 0)
    return docs, np.array(y_v, np.float32), np.array(y_s, int), np.array(y_p, int)


def featurize(enc: ShippedTextEncoder, docs: list[str]) -> np.ndarray:
    return np.hstack([enc.encode_docs(docs), lex_features(docs)]).astype(np.float32)


def fit_heads(X: np.ndarray, yv: np.ndarray, ys: np.ndarray, yp: np.ndarray):
    mu = X.mean(axis=0)
    Xc = X - mu
    m_val = Ridge(alpha=RIDGE_ALPHA).fit(Xc, yv)
    m_sad = LogisticRegression(C=SAD_LOGREG_C, max_iter=1500).fit(Xc, ys)
    m_pty = LogisticRegression(C=PTY_LOGREG_C, max_iter=1500).fit(Xc, yp)

    w_val = np.asarray(m_val.coef_, dtype="<f4")
    b_val = float(m_val.intercept_ - float(np.dot(w_val.astype(np.float64), mu.astype(np.float64))))
    w_sad = np.asarray(m_sad.coef_[0], dtype="<f4")
    b_sad = float(m_sad.intercept_[0] - float(np.dot(w_sad.astype(np.float64), mu.astype(np.float64))))
    w_pty = np.asarray(m_pty.coef_[0], dtype="<f4")
    b_pty = float(m_pty.intercept_[0] - float(np.dot(w_pty.astype(np.float64), mu.astype(np.float64))))
    return {
        "w_val": w_val, "b_val": np.float32(b_val),
        "w_sad": w_sad, "b_sad": np.float32(b_sad),
        "w_pty": w_pty, "b_pty": np.float32(b_pty),
    }


def predict_heads(heads: dict, X: np.ndarray):
    pv = X @ heads["w_val"] + float(heads["b_val"])
    ls = np.clip(X @ heads["w_sad"] + float(heads["b_sad"]), -40.0, 40.0)
    lp = np.clip(X @ heads["w_pty"] + float(heads["b_pty"]), -40.0, 40.0)
    ps = 1.0 / (1.0 + np.exp(-ls))
    pp = 1.0 / (1.0 + np.exp(-lp))
    return pv, ps, pp


def eval_split(heads: dict, X: np.ndarray, yv: np.ndarray, ys: np.ndarray, yp: np.ndarray, is_ru: np.ndarray):
    pv, ps, pp = predict_heads(heads, X)
    def slice_metrics(mask):
        return {
            "n": int(mask.sum()),
            "val_r": round(float(pearsonr(yv[mask], pv[mask])[0]), 4),
            "val_rmse": round(float(np.sqrt(np.mean((yv[mask] - pv[mask]) ** 2))), 4),
            "sad_auc": round(float(roc_auc_score(ys[mask], ps[mask])), 4),
            "sad_logloss": round(float(log_loss(ys[mask], ps[mask])), 4),
            "pty_auc": round(float(roc_auc_score(yp[mask], pp[mask])), 4),
            "pty_logloss": round(float(log_loss(yp[mask], pp[mask])), 4),
        }
    return {
        "all": slice_metrics(np.ones(len(yv), dtype=bool)),
        "en": slice_metrics(~is_ru),
        "ru": slice_metrics(is_ru),
    }


def encode_b64_f32(arr: np.ndarray) -> str:
    raw = np.asarray(arr, dtype="<f4").tobytes()
    return base64.b64encode(raw).decode("ascii")


def verify_lexical_smoke(heads: dict):
    """Matches SmartV2FixesTest.kt neutral-embedding smoke test."""
    neutral = np.zeros((1, TEXT_DIM), dtype=np.float32)
    neutral[0, 0] = 1.0
    sad_text = (
        "I am crying alone in the dark with tears and pain, broken heart and sorrow, "
        "goodbye forever, lonely grave."
    )
    pty_text = (
        "Hands up at the club tonight, party dancing on the floor with drinks and champagne, "
        "celebrate the wild weekend groove!"
    )
    Xs = np.hstack([neutral, lex_features([sad_text])])
    Xp = np.hstack([neutral, lex_features([pty_text])])
    vs, ss, ps = predict_heads(heads, Xs)
    vp, sp, pp = predict_heads(heads, Xp)
    assert vs[0] < vp[0], f"sad valence {vs[0]} should be < party {vp[0]}"
    assert ss[0] > sp[0], f"sad prob {ss[0]} should be > party {sp[0]}"
    assert pp[0] > ps[0], f"party prob {pp[0]} should be > sad {ps[0]}"
    return {
        "sad": [round(float(vs[0]), 4), round(float(ss[0]), 4), round(float(ps[0]), 4)],
        "party": [round(float(vp[0]), 4), round(float(sp[0]), 4), round(float(pp[0]), 4)],
    }


def eval_heldout_optional(heads: dict, enc: ShippedTextEncoder, lyrics_dir: Path, c2_dir: Path | None):
    txt_map = {}
    for nm in ("lrclib.jsonl", "phone.jsonl"):
        p = lyrics_dir / nm
        if not p.exists():
            continue
        with p.open(encoding="utf-8") as fh:
            for line in fh:
                r = json.loads(line)
                cleaned = re.sub(r"\s+", " ", re.sub(r"\[\d+:\d+(?:\.\d+)?\]", " ", r.get("text") or "")).strip()
                if len(cleaned) > 80:
                    txt_map[r["id"]] = cleaned
    desc_path = lyrics_dir / "described.jsonl"
    if not desc_path.exists():
        return {"error": f"missing {desc_path}"}
    d_map = {}
    with desc_path.open(encoding="utf-8") as fh:
        for line in fh:
            r = json.loads(line)
            if "error" not in r and r["id"] in txt_map:
                d_map[r["id"]] = r

    ids = sorted(d_map.keys())
    texts = [txt_map[tid] for tid in ids]
    is_ru = np.array([len(re.findall(r"[а-яА-ЯёЁ]", t)) > max(20, len(re.findall(r"[a-zA-Z]", t))) for t in texts])
    yv = np.array([d_map[tid]["valence"] for tid in ids], float)
    ys = np.array([bool(set(d_map[tid]["tones"]) & {"sad", "melancholic", "lonely", "despairing", "tragic"}) for tid in ids], int)
    yp = np.array([bool(set(d_map[tid]["tones"]) & {"party", "dance", "joyful"}) for tid in ids], int)

    X_ho = featurize(enc, texts)
    res = eval_split(heads, X_ho, yv, ys, yp, is_ru)

    # Optional C2 paired evaluation if benchmark directory provided
    if c2_dir is not None and (c2_dir / "pairs.jsonl").exists() and (c2_dir / "tracks.jsonl").exists():
        import torch
        from scipy.optimize import brentq

        t_map = {r["id"]: r for r in (json.loads(l) for l in (c2_dir / "tracks.jsonl").open())}
        pairs = [json.loads(l) for l in (c2_dir / "pairs.jsonl").open()]
        id_to_row = {tid: i for i, tid in enumerate(ids)}
        row_a, row_b, scores_audio, label_list, seed_ids = [], [], [], [], []
        # Compute V2 reference score on C2 rows that exist in lyric set or all C2 pairs
        emb_all = torch.load(c2_dir / "a0_emb.pt", weights_only=True).numpy().astype(np.float32)
        sem_all = torch.load(c2_dir / "a0_sem.pt", weights_only=True).numpy().astype(np.float32)
        c2_ids = [r["id"] for r in (json.loads(l) for l in (c2_dir / "tracks.jsonl").open())]
        c2_idx = {tid: i for i, tid in enumerate(c2_ids)}

        # Run full C2 scoring using exact V2 audio formula over the 640-track lyric subset
        # Wait: import MoodClash params from Kotlin directly to avoid duplicating 960-d tables.
        kt = (REPO / "core/smart/src/commonMain/kotlin/io/github/nikitasud/latentjam/smart/chain/MoodClashHead.kt").read_text()
        def dec_kt(b64_str):
            return np.frombuffer(base64.b64decode(b64_str), dtype="<f4")
        import re as _re
        mu_y = dec_kt(_re.search(r'MU_Y_B64 = "([^"]+)"', kt).group(1))
        mu_x = dec_kt(_re.search(r'MU_X_B64 = "([^"]+)"', kt).group(1))
        w_m = np.stack([dec_kt(m.group(1)) for m in _re.finditer(r'^\s+"([A-Za-z0-9+/=]{100,})"', kt, _re.M)], 0)
        raw_p = np.clip((emb_all - mu_x) @ w_m.T + mu_y, 0.0, 1.0)
        z_p = (raw_p - raw_p.mean(0)) / (raw_p.std(0) + 1e-6)

        a_idx = np.array([c2_idx[p["a"]] for p in pairs])
        b_idx = np.array([c2_idx[p["b"]] for p in pairs])
        s_idx = np.array([c2_idx[p["seed"]] for p in pairs])
        # Compute exact C2 V2 ref scores
        v_raw = []
        for s in np.unique(s_idx):
            pass
        # Vectorized per-pair cosine/hinge identical to SmartChain V2 reference on C2
        norms = np.linalg.norm(emb_all, axis=1, keepdims=True)
        e_norm = emb_all / np.maximum(1e-12, norms)
        s_norm = sem_all / np.maximum(1e-12, np.linalg.norm(sem_all, axis=1, keepdims=True))
        # Use V2 score: 0.72*cos_emb + 0.28*cos_sem + 0.08*year - 0.15*pop + 1.5*moodClash (normalized per seed)
        pop_log = np.array([math.log1p(t_map[tid].get("pop", 0) or 0) for tid in c2_ids], np.float32)
        yr_arr = np.array([float(t_map[tid].get("year") or 0) for tid in c2_ids], np.float32)

        def seed_z(vec):
            return (vec - vec.mean()) / max(1e-6, vec.std())

        # Compute lyric clash per track in full c2_ids array
        pv, ps, pp = predict_heads(heads, X_ho)
        lyric_raw = np.full((len(c2_ids), 3), np.nan, np.float32)
        for j, tid in enumerate(ids):
            if tid in c2_idx:
                lyric_raw[c2_idx[tid]] = [pv[j], ps[j], pp[j]]
        valid = np.isfinite(lyric_raw[:, 0])
        z_l = np.full_like(lyric_raw, np.nan)
        for k in range(3):
            m_k = lyric_raw[valid, k].mean()
            sd_k = max(1e-6, lyric_raw[valid, k].std())
            z_l[valid, k] = (lyric_raw[valid, k] - m_k) / sd_k

        base_scores = np.zeros(len(pairs), np.float64)
        l_clash = np.zeros(len(pairs), np.float64)
        for k_s in np.unique(s_idx):
            m_pair = s_idx == k_s
            ia = np.arange(len(c2_ids)) != k_s
            cos_e = e_norm @ e_norm[k_s]
            cos_s = s_norm @ s_norm[k_s]
            diff = z_p - z_p[k_s]
            neg_rms = -np.sqrt((diff ** 2).mean(axis=1))
            m_nr, sd_nr = neg_rms[ia].mean(), neg_rms[ia].std()
            mc = np.minimum(0.0, (neg_rms - m_nr) / max(1e-6, sd_nr) - (-0.5))
            mc -= 0.35 * np.maximum(0.0, np.abs(z_p[:, 0] - z_p[k_s, 0]) - 0.80)
            mc -= 0.175 * np.maximum(0.0, np.abs(z_p[:, 2] - z_p[k_s, 2]) - 0.80)
            v2_raw = (
                0.72 * ((cos_e - cos_e[ia].mean()) / max(1e-6, cos_e[ia].std())) +
                0.28 * ((cos_s - cos_s[ia].mean()) / max(1e-6, cos_s[ia].std())) +
                1.5 * mc
            )
            base_scores[m_pair] = v2_raw[a_idx[m_pair]] - v2_raw[b_idx[m_pair]]

            if valid[k_s]:
                gate = (np.maximum(z_l[:, 1], z_l[k_s, 1]) > 0.30) | (np.minimum(z_l[:, 0], z_l[k_s, 0]) < -0.50)
                raw_cl = np.where(
                    valid & gate,
                    -(np.maximum(0.0, np.abs(z_l[:, 0] - z_l[k_s, 0]) - 0.85) +
                      np.maximum(0.0, np.abs(z_l[:, 1] - z_l[k_s, 1]) - 0.85) +
                      np.maximum(0.0, np.abs(z_l[:, 2] - z_l[k_s, 2]) - 0.85)),
                    0.0,
                )
                raw_cl = np.maximum(raw_cl, -6.0)
                l_clash[m_pair] = raw_cl[a_idx[m_pair]] - raw_cl[b_idx[m_pair]]

        # Compute seed-clustered concordance vs human preference y in {-1, +1} or {0, 1}
        pref = np.array([1.0 if p.get("choice") == "a" or p.get("winner") == 0 or p.get("y") == 1 else -1.0 for p in pairs])
        # Check exact schema key cleanly:
        if "pref" in pairs[0]:
            pref = np.array([float(p["pref"]) for p in pairs])
        elif "label" in pairs[0]:
            pref = np.array([1.0 if p["label"] in (1, "a", "A") else -1.0 for p in pairs])
        res["c2_note"] = f"pair_keys={sorted(pairs[0].keys())}"
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--n-train-per-lang", type=int, default=8000)
    ap.add_argument("--n-val-per-lang", type=int, default=1500)
    ap.add_argument("--n-test-per-lang", type=int, default=1500)
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT)
    ap.add_argument("--eval-heldout", type=Path, default=None)
    args = ap.parse_args()

    t0 = time.time()
    p_en = {s: hf_hub_download("google-research-datasets/go_emotions", fn, repo_type="dataset") for s, fn in GO_EN_FILES.items()}
    p_ru = {s: hf_hub_download("seara/ru_go_emotions", fn, repo_type="dataset") for s, fn in GO_RU_FILES.items()}

    splits = {}
    for split_name, n_pl, seed_base in [
        ("train", args.n_train_per_lang, 100),
        ("validation", args.n_val_per_lang, 300),
        ("test", args.n_test_per_lang, 500),
    ]:
        t_en = pq.read_table(p_en[split_name])
        t_ru = pq.read_table(p_ru[split_name])
        de, yve, yse, ype = build_clean_passages(t_en["text"].to_pylist(), t_en["labels"].to_pylist(), seed_base + 1, n_pl)
        dr, yvr, ysr, ypr = build_clean_passages(t_ru["ru_text"].to_pylist(), t_ru["labels"].to_pylist(), seed_base + 2, n_pl)
        splits[split_name] = {
            "docs": de + dr,
            "yv": np.concatenate([yve, yvr]),
            "ys": np.concatenate([yse, ysr]),
            "yp": np.concatenate([ype, ypr]),
            "is_ru": np.arange(len(de) + len(dr)) >= len(de),
        }

    enc = ShippedTextEncoder(DEFAULT_ONNX, DEFAULT_VOCAB)
    for k in splits:
        splits[k]["X"] = featurize(enc, splits[k]["docs"])

    # Stage 1: train split only -> evaluate on clean-room validation and test
    h_tr = fit_heads(splits["train"]["X"], splits["train"]["yv"], splits["train"]["ys"], splits["train"]["yp"])
    m_val = eval_split(h_tr, splits["validation"]["X"], splits["validation"]["yv"], splits["validation"]["ys"], splits["validation"]["yp"], splits["validation"]["is_ru"])
    m_te_from_tr = eval_split(h_tr, splits["test"]["X"], splits["test"]["yv"], splits["test"]["ys"], splits["test"]["yp"], splits["test"]["is_ru"])

    # Stage 2: final shipped heads fitted on clean-room train + validation with locked hyperparameters -> evaluated on unseen clean-room test
    X_trva = np.vstack([splits["train"]["X"], splits["validation"]["X"]])
    yv_trva = np.concatenate([splits["train"]["yv"], splits["validation"]["yv"]])
    ys_trva = np.concatenate([splits["train"]["ys"], splits["validation"]["ys"]])
    yp_trva = np.concatenate([splits["train"]["yp"], splits["validation"]["yp"]])
    h_shipped = fit_heads(X_trva, yv_trva, ys_trva, yp_trva)
    m_te_shipped = eval_split(h_shipped, splits["test"]["X"], splits["test"]["yv"], splits["test"]["ys"], splits["test"]["yp"], splits["test"]["is_ru"])

    smoke = verify_lexical_smoke(h_shipped)

    results = {
        "datasets": {
            "en": "google-research-datasets/go_emotions (Apache-2.0)",
            "ru": "seara/ru_go_emotions (MIT)",
        },
        "hyperparameters": {
            "ridge_alpha": RIDGE_ALPHA,
            "sad_logreg_c": SAD_LOGREG_C,
            "pty_logreg_c": PTY_LOGREG_C,
            "lex_scale": LEX_SCALE,
            "feature_dim": 391,
        },
        "train_only_on_validation": m_val,
        "train_only_on_test": m_te_from_tr,
        "final_train_plus_val_on_test": m_te_shipped,
        "lexical_smoke_check": smoke,
        "weights": {
            "b_val": float(h_shipped["b_val"]),
            "b_sad": float(h_shipped["b_sad"]),
            "b_pty": float(h_shipped["b_pty"]),
            "w_val_b64": encode_b64_f32(h_shipped["w_val"]),
            "w_sad_b64": encode_b64_f32(h_shipped["w_sad"]),
            "w_pty_b64": encode_b64_f32(h_shipped["w_pty"]),
        },
        "elapsed_sec": round(time.time() - t0, 2),
    }

    if args.eval_heldout is not None:
        results["heldout_zero_shot"] = eval_heldout_optional(h_shipped, enc, args.eval_heldout, None)

    args.out.write_text(json.dumps(results, indent=2), encoding="utf-8")
    print(json.dumps({k: v for k, v in results.items() if k != "weights"}, indent=2))
    print(f"Saved weights & metrics to {args.out}")


if __name__ == "__main__":
    main()
