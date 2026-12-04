# Third-Party Notices

AM Light is licensed under the **MIT License** (see [LICENSE](LICENSE)).

The following permissive open-source projects and assets are acknowledged for design/endpoint reference, inspiration, or bundled font distribution. All backend and UI implementations in AM Light are written natively in pure Rust.

---

## 1. CirrusMusic

- **Repository**: <https://github.com/Guang233/CirrusMusic>
- **License**: MIT License
- **Usage**: Referenced for NetEase Cloud Music recommendation, listening history, and endpoint flow design in AM Light's pure-Rust NetEase backend (`src/netease_api.rs`). No C++/Qt code or LGPL/Apache third-party assets from CirrusMusic are included in AM Light.

```text
MIT License

Copyright (c) 2026 guang233

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 2. NeteaseCloudMusicApiEnhanced (`api-enhanced`)

- **Repository**: <https://github.com/NeteaseCloudMusicApiEnhanced/api-enhanced>
- **License**: MIT License
- **Usage**: Referenced for public NetEase Cloud Music HTTP/EAPI endpoint parameter schemas.

```text
MIT License

Copyright (c) 2013-2022 Binaryify

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 3. BBPlayer

- **Repository**: <https://github.com/bbplayer-app/bbplayer>
- **License**: MIT License
- **Usage**: Referenced for Bilibili audio/music recommendation, watch history, collection/series, and CDN selection patterns in AM Light's pure-Rust Bilibili backend (`src/bilibili_api.rs`).

```text
MIT License

Copyright (c) 2025 Roitium.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 4. Inter Variable Font

- **Repository**: <https://github.com/rsms/inter>
- **License**: SIL Open Font License, Version 1.1
- **Copyright**: `Copyright (c) 2016 The Inter Project Authors`
- **Full License Text**: Bundled at [assets/fonts/OFL.txt](assets/fonts/OFL.txt).

---

## Clean-Room Statement

AM Light's Spotify and QQ Music backends are independent clean-room pure-Rust implementations built solely against observed public platform HTTP/wire protocols. No source code, scripts, parsers, or binary assets from any copyleft (GPL/AGPL/LGPL) or proprietary project are incorporated into AM Light.
