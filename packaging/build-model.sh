#!/usr/bin/env bash
# Converts Helsinki-NLP/opus-mt-tc-big-en-pt (CC BY 4.0) to CTranslate2 int8 and publishes it as
# the release "models-1", from where the installers download it.
set -euo pipefail
W=$(mktemp -d)
python3 -m venv "$W/venv"
"$W/venv/bin/pip" install --quiet ctranslate2==4.9.4 sentencepiece==0.2.3 'transformers<5' torch --extra-index-url https://download.pytorch.org/whl/cpu
"$W/venv/bin/ct2-transformers-converter" --model Helsinki-NLP/opus-mt-tc-big-en-pt --quantization int8 \
  --copy_files source.spm target.spm --output_dir "$W/model"
cat > "$W/model/LICENSE.txt" <<'L'
opus-mt-tc-big-en-pt, by Helsinki-NLP (University of Helsinki), licensed CC BY 4.0.
https://huggingface.co/Helsinki-NLP/opus-mt-tc-big-en-pt
Changed: converted to CTranslate2 with int8 quantization.
L
tar -C "$W/model" -czf "$W/opus-en-pt-int8.tar.gz" .
gh release create models-1 --latest=false --title "Translation model" --notes "opus-mt-tc-big-en-pt (Helsinki-NLP, CC BY 4.0) for CTranslate2. Downloaded by the installers." "$W/opus-en-pt-int8.tar.gz"
