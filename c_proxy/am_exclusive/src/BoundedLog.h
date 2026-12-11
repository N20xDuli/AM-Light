#pragma once

#include <windows.h>

#include <cstdint>
#include <limits>
#include <mutex>
#include <string>
#include <string_view>

namespace ammod::logging {

inline std::wstring BackupPath(const std::wstring& path, unsigned index) {
    return path + L"." + std::to_wstring(index);
}

inline bool TryGetFileSize(const std::wstring& path, std::uint64_t& outSize) noexcept {
    WIN32_FILE_ATTRIBUTE_DATA data{};
    if (!GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &data)) {
        return false;
    }
    if ((data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
        return false;
    }
    ULARGE_INTEGER li{};
    li.LowPart = data.nFileSizeLow;
    li.HighPart = data.nFileSizeHigh;
    outSize = li.QuadPart;
    return true;
}

inline void RotateIfNeeded(const std::wstring& path,
                           std::uint64_t maxBytes,
                           unsigned backups) noexcept {
    if (maxBytes == 0 || backups == 0 || path.empty()) return;
    std::uint64_t size = 0;
    if (!TryGetFileSize(path, size) || size < maxBytes) return;

    for (unsigned index = backups; index > 0; --index) {
        const auto destination = BackupPath(path, index);
        DeleteFileW(destination.c_str());
        const auto source = index == 1 ? path : BackupPath(path, index - 1);
        if (GetFileAttributesW(source.c_str()) == INVALID_FILE_ATTRIBUTES) {
            continue;
        }
        MoveFileExW(source.c_str(), destination.c_str(), MOVEFILE_REPLACE_EXISTING);
    }
}

inline std::string Utf8(std::wstring_view value) noexcept {
    if (value.empty() || value.size() > static_cast<std::size_t>(std::numeric_limits<int>::max())) {
        return {};
    }
    const int sourceLength = static_cast<int>(value.size());
    const int bytes = WideCharToMultiByte(CP_UTF8, 0, value.data(), sourceLength,
                                          nullptr, 0, nullptr, nullptr);
    if (bytes <= 0) return {};
    std::string result(static_cast<std::size_t>(bytes), '\0');
    if (WideCharToMultiByte(CP_UTF8, 0, value.data(), sourceLength,
                            result.data(), bytes, nullptr, nullptr) != bytes) {
        return {};
    }
    return result;
}

inline void AppendWideLine(const std::wstring& path,
                           std::mutex& mutex,
                           std::wstring_view line,
                           std::uint64_t maxBytes,
                           unsigned backups = 2) noexcept {
    if (path.empty()) return;
    auto utf8 = Utf8(line);
    if (utf8.empty() && !line.empty()) return;
    utf8.push_back('\n');
    std::lock_guard lock(mutex);
    RotateIfNeeded(path, maxBytes, backups);
    HANDLE h = CreateFileW(path.c_str(), FILE_APPEND_DATA,
                           FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                           nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (h == INVALID_HANDLE_VALUE) return;
    DWORD written = 0;
    WriteFile(h, utf8.data(), static_cast<DWORD>(utf8.size()), &written, nullptr);
    CloseHandle(h);
}

} // namespace ammod::logging
