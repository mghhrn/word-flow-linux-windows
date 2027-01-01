# Test audio

Only audio that may be public. Never add a recording of someone who has not agreed to that.

| Files | Source | Licence |
|---|---|---|
| `jfk.wav` | John F. Kennedy's inaugural address, 20 January 1961. A work of the United States government | Public domain |
| `1272-*.wav` | [LibriSpeech](https://www.openslr.org/12), `dev-clean`, speaker 1272. V. Panayotov, G. Chen, D. Povey and S. Khudanpur, "Librispeech: an ASR corpus based on public domain audio books", ICASSP 2015. Converted from FLAC to WAV, otherwise unchanged | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| `fa/fleurs-*.wav` | [FLEURS](https://huggingface.co/datasets/google/fleurs), `fa_ir`, `dev`, in Persian. A. Conneau and others, "FLEURS: Few-shot Learning Evaluation of Universal Representations of Speech", 2022. Converted to 16-bit samples, otherwise unchanged | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |

- `*.txt` is what is really said. `dev score` counts the errors against it.
- `mac.tsv` is what the Mac app writes for the same audio. `dev same` compares with it and fails if a word differs.
  Punctuation may differ: when two readings are almost equally likely, rounding decides. Seen so far on Linux: a full
  stop or an ellipsis after a sentence, and one comma beside a quotation mark.
