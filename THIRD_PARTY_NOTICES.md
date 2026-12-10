# Third-Party Notices

AM Light is licensed under the **MIT License** (see [LICENSE](LICENSE)).

The following permissive open-source projects and assets are acknowledged for design/endpoint reference, inspiration, bundled font distribution, or optional Windows native audio-hook integration. Core AM Light backends and UI are written natively in Rust, alongside two small Windows C/C++ native helper DLLs (`c_proxy/amp_proxy.dll` for COM marshaling and `c_proxy/am_exclusive_hook.dll` derived from AMExclusive for optional Apple Music Native WASAPI Exclusive output).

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

## 5. AMExclusive

- **Repository**: <https://github.com/AntiOblivionis/AMExclusive>
- **License**: MIT License
- **Usage**: Provides the WASAPI Exclusive output (SRC bypass), bit-perfect PCM tap, optional compatible format conversion, and lossless quality-lock audio hook embedded in AM Light's Apple Music Native backend (`c_proxy/am_exclusive/`, `c_proxy/am_exclusive_hook.dll`, and the protocol-compatible Rust broker in `src/am_exclusive.rs`).

```text
MIT License

Copyright (c) 2026 AMExclusive contributors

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

## 6. MinHook v1.3.4

- **Repository**: <https://github.com/TsudaKageyu/minhook>
- **License**: BSD 2-Clause License
- **Usage**: Statically linked inside `c_proxy/am_exclusive_hook.dll` (`c_proxy/am_exclusive/third_party/minhook-1.3.4/`) to hook Windows x64 CoreAudio/CoreMedia entry points for AMExclusive WASAPI Exclusive mode.

```text
MinHook - The Minimalistic API Hooking Library for x64/x86
Copyright (C) 2009-2017 Tsuda Kageyu.
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:

 1. Redistributions of source code must retain the above copyright
    notice, this list of conditions and the following disclaimer.
 2. Redistributions in binary form must reproduce the above copyright
    notice, this list of conditions and the following disclaimer in the
    documentation and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED
TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER
OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

Portions of this software are Copyright (c) 2008-2009, Vyacheslav Patkov.
Hacker Disassembler Engine 64 C — BSD 2-Clause License.
```

---

## 7. rigtorp/SPSCQueue

- **Repository**: <https://github.com/rigtorp/SPSCQueue>
- **License**: MIT License
- **Usage**: Header-only lock-free bounded SPSC queue used on the real-time audio path inside `c_proxy/am_exclusive_hook.dll` (`c_proxy/am_exclusive/third_party/rigtorp-SPSCQueue/`).

```text
The MIT License (MIT)

Copyright (c) 2018 Erik Rigtorp <erik@rigtorp.se>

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

## Clean-Room Statement

AM Light's Spotify and QQ Music backends are independent clean-room pure-Rust implementations built solely against observed public platform HTTP/wire protocols. No source code, scripts, parsers, or binary assets from any copyleft (GPL/AGPL/LGPL) or proprietary project are incorporated into AM Light.
