# Builds dist\stremio-central-server-<version>-windows-x86_64.exe.
# Needs: Visual Studio 2022 Build Tools (C++), Git, Inno Setup 6, and the Linux package in dist\
# (the web player comes from it, so both systems get exactly the same one).
# -VcpkgInstalled reuses libraries already built; -Triplet names their kind.
param(
  [string]$VcpkgInstalled = '',
  [string]$Triplet = 'x64-windows-static-md-release',
  [string]$Work = ''
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$src = (Resolve-Path "$PSScriptRoot\..\..").Path
Set-Location $src
if (-not $Work) { $Work = "$src\build\windows" }
New-Item -ItemType Directory -Force $Work, "$src\dist" | Out-Null
$version = (Get-Content VERSION).Trim()
$pins = @{}
Get-Content packaging\versions.env | Where-Object { $_ -match '^\w+=' } | ForEach-Object { $k, $v = $_ -split '=', 2; $pins[$k] = $v }
function Step($t) { Write-Host "`n==> $t" }
function Run { $exe, $rest = $args; & $exe @rest; if ($LASTEXITCODE) { throw "$exe failed ($LASTEXITCODE)" } }
function Fetch($url, $file) { if (-not (Test-Path $file)) { Invoke-WebRequest -UseBasicParsing $url -OutFile "$file.part"; Move-Item "$file.part" $file } }

Step 'Compiler'
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
cmd /c "`"$vs\VC\Auxiliary\Build\vcvars64.bat`" >nul && set" | ForEach-Object { if ($_ -match '^([^=]+)=(.*)$') { Set-Item "env:$($Matches[1])" $Matches[2] } }

if (-not $VcpkgInstalled) {
  Step 'libtorrent and OpenSSL'
  $VcpkgInstalled = "$Work\vcpkg_installed"
  if (-not (Test-Path "$Work\vcpkg\vcpkg.exe")) {
    Run git clone -q https://github.com/microsoft/vcpkg "$Work\vcpkg"
    Run git -C "$Work\vcpkg" checkout -q ((Get-Content server\vcpkg.json | ConvertFrom-Json).'builtin-baseline')
    Run cmd /c "$Work\vcpkg\bootstrap-vcpkg.bat" -disableMetrics
  }
  Run "$Work\vcpkg\vcpkg.exe" install --x-manifest-root="$src\server" --x-install-root="$VcpkgInstalled" --triplet $Triplet --host-triplet $Triplet `
    --overlay-triplets="$src\server\triplets" --overlay-ports="$src\server\vcpkg-overlays"
}

Step 'Server'
if (Test-Path "$Work\vcpkg") { $env:VCPKG_ROOT = "$Work\vcpkg" }
$env:VCPKG_INSTALLED_DIR = $VcpkgInstalled
$env:VCPKGRS_TRIPLET = $Triplet
$env:PKG_CONFIG_PATH = "$VcpkgInstalled\$Triplet\lib\pkgconfig"
$env:CARGO_TARGET_DIR = "$Work\target"
# The C code of some libraries keeps the folder it was compiled from, so they are downloaded here
# and not to the user folder.
$env:CARGO_HOME = "$Work\cargo"
# Keeps the folders, and with them the user name, of the computer that builds out of the binaries.
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~ --remap-path-prefix=$src=."
$env:STREMIO_SERVER_VERSION = $version
Push-Location server; try { Run cargo build --release --locked -p server --bin server } finally { Pop-Location }

Step 'whisper.cpp'
if (-not (Test-Path "$Work\whisper.cpp")) {
  Run git init -q "$Work\whisper.cpp"
  Run git -C "$Work\whisper.cpp" fetch -q --depth 1 https://github.com/ggml-org/whisper.cpp $pins.WHISPER_COMMIT
  Run git -C "$Work\whisper.cpp" checkout -q FETCH_HEAD
}
$vk = "$Work\vk"
if (-not (Test-Path "$vk\Library\bin\glslc.exe")) {
  Fetch "https://github.com/mamba-org/micromamba-releases/releases/$($pins.MICROMAMBA_VERSION)/download/micromamba-win-64.exe" "$Work\micromamba.exe"
  Run "$Work\micromamba.exe" create -y -q -r "$Work\mamba" -p $vk -c conda-forge --override-channels shaderc libvulkan-headers libvulkan-loader spirv-headers ninja cmake
}
$cmake = "$vk\Library\bin\cmake.exe"
$l = "$vk\Library" -replace '\\', '/'
$ninja = (Get-ChildItem $vk -Recurse -Filter ninja.exe | Select-Object -First 1).FullName
Run $cmake -G Ninja "-DCMAKE_MAKE_PROGRAM=$ninja" -S "$Work\whisper.cpp" -B "$Work\whisper-build" -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=cl -DCMAKE_CXX_COMPILER=cl `
  -DGGML_NATIVE=OFF -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DGGML_VULKAN=ON -DBUILD_SHARED_LIBS=ON -DWHISPER_BUILD_TESTS=OFF `
  "-DVulkan_INCLUDE_DIR=$l/include" "-DVulkan_LIBRARY=$l/lib/vulkan-1.lib" "-DVulkan_GLSLC_EXECUTABLE=$l/bin/glslc.exe" "-DSPIRV-Headers_DIR=$l/share/cmake/SPIRV-Headers"
Run $cmake --build "$Work\whisper-build"

Step 'Package'
$name = "stremio-central-server-$version"
$out = "$Work\package"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force "$out\subtitles\whisper\bin", "$out\tools\ffmpeg\bin" | Out-Null
Copy-Item "$Work\target\release\server.exe" $out
Run tar -xzf "dist\$name-linux-x86_64.tar.gz" -C $Work "$name-linux-x86_64/web" "$name-linux-x86_64/licenses"
Move-Item "$Work\$name-linux-x86_64\web", "$Work\$name-linux-x86_64\licenses" $out
Copy-Item subtitles\*.py "$out\subtitles"
Get-ChildItem "$Work\whisper-build" -Recurse -Include whisper-cli.exe, whisper-server.exe, *.dll | Copy-Item -Destination "$out\subtitles\whisper\bin"
$f = "jellyfin-ffmpeg_$($pins.FFMPEG_VERSION)_portable_win64-clang-gpl.zip"
Fetch "https://github.com/jellyfin/jellyfin-ffmpeg/releases/download/v$($pins.FFMPEG_VERSION)/$f" "$Work\$f"
Expand-Archive "$Work\$f" "$out\tools\ffmpeg\bin" -Force
# Python for the subtitle scripts, with its libraries, so nothing has to be installed on the computer.
Fetch "https://www.nuget.org/api/v2/package/python/$($pins.PYTHON_VERSION)" "$Work\python.zip"
Expand-Archive "$Work\python.zip" "$Work\python-pkg" -Force
Copy-Item -Recurse "$Work\python-pkg\tools" "$out\subtitles\python"
Run "$out\subtitles\python\python.exe" -m pip install --quiet --disable-pip-version-check -r subtitles\requirements.txt
Fetch 'https://aka.ms/vs/17/release/vc_redist.x64.exe' "$Work\vc_redist.x64.exe"
Copy-Item "$Work\vc_redist.x64.exe", packaging\windows\setup.ps1, packaging\windows\update.ps1, VERSION, README.md $out

$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 not found' }
Run $iscc /Q "/DVersion=$version" "/DPackage=$out" "/O$src\dist" packaging\windows\installer.iss
$exe = "dist\$name-windows-x86_64.exe"
"$((Get-FileHash $exe -Algorithm SHA256).Hash.ToLower())  $name-windows-x86_64.exe" | Set-Content -Encoding ascii "$exe.sha256"
Get-ChildItem dist
