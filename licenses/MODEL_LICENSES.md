# AI Model Licenses — RuhManga AI Studio

AI model weights are **NOT bundled** inside the Windows installer or portable ZIP. They are downloaded on demand (or reused from an existing verified directory) via **Model Merkezi** using pinned SHA-256 manifests (`manifests/models/*.json`):

| Model ID | Task | License |
| :--- | :--- | :--- |
| `comic-text-bubble-rtdetr-v2-fp32` | Text & Bubble Detection | Apache-2.0 |
| `comic-text-mask-fp32` | Pixel Text Segmentation | MIT |
| `comic-text-mask-distill-int8` *(Optional Experimental)* | Fast Glyph Segmentation | DINOv3 License (Meta — NOT MIT) |
| `manga-ocr-base-onnx` | Japanese OCR | Apache-2.0 |
| `manga-ocr-2025-onnx` *(Optional Compact)* | Japanese OCR | Derived from kha-white/manga-ocr (Apache-2.0; verify before commercial redistribution) |
| `paddle-ocr-v5-{korean,chinese,english}` | Korean / Chinese / English OCR | Apache-2.0 |
| `hy-mt3-1.8b-q4-k-m` & `hy-mt3-7b-q4-k-m` | Local Turkish Translation (GGUF) | Apache-2.0 |
| `qwen3.5-9b-q4-k-m` *(Optional)* | General Context / Semantic Evaluator | Apache-2.0 |
| `lama-manga-dynamic-fp32` | Artwork-Preserving Inpainting | Apache-2.0 |
