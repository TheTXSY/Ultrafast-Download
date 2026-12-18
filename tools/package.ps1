param(
    [switch]$Offline,
    [string]$DotNet = "dotnet",
    [string]$OutputDirectory
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location -LiteralPath $root
try {
    $hostTriple = ((rustc -vV | Select-String -Pattern '^host: ').Line -replace '^host: ', '').Trim()
    $buildArgs = @('build', '--locked', '--release')
    if ($Offline) { $buildArgs += '--offline' }
    $previousInspectorHash = $env:UFD_INSPECTOR_SHA256
    try {
        if ($hostTriple -like '*windows*') {
            & cargo @buildArgs --bin ufd-inspect
            if ($LASTEXITCODE -ne 0) { throw 'UFD inspection worker build failed' }
            $inspectorHash = (Get-FileHash -LiteralPath 'target/release/ufd-inspect.exe' -Algorithm SHA256).Hash
            $env:UFD_INSPECTOR_SHA256 = $inspectorHash
        }
        & cargo @buildArgs --bin ufd --bin ufd-boost
        if ($LASTEXITCODE -ne 0) { throw 'UFD release build failed' }
    } finally {
        $env:UFD_INSPECTOR_SHA256 = $previousInspectorHash
    }

    $version = ((Get-Content -LiteralPath 'Cargo.toml' | Select-String -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value)
    $dist = if ($OutputDirectory) { [IO.Path]::GetFullPath($OutputDirectory, $root) } else { Join-Path $root 'dist' }
    $label = "UFD-$version-$hostTriple"
    $package = Join-Path $dist $label
    New-Item -ItemType Directory -Path $package -Force | Out-Null
    $executableSuffix = if ($hostTriple -like '*windows*') { '.exe' } else { '' }
    $platform = if ($hostTriple -like '*windows*') { 'win' } elseif ($hostTriple -like '*darwin*') { 'osx' } else { 'linux' }
    $arch = if ($hostTriple -like 'aarch64*') { 'arm64' } else { 'x64' }
    $rid = "$platform-$arch"
    $publish = Join-Path $root "target/desktop-publish/$rid"
    $env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
    if (-not $Offline) {
        & $DotNet restore desktop/Ufd.Desktop.csproj --locked-mode -r $rid -p:SelfContained=true
        if ($LASTEXITCODE -ne 0) { throw 'Restoring locked desktop dependencies failed' }
    }
    & $DotNet publish desktop/Ufd.Desktop.csproj -c Release -r $rid --self-contained true --no-restore -o $publish
    if ($LASTEXITCODE -ne 0) { throw 'Publishing desktop application failed' }
    $desktopFiles = @(Get-ChildItem -LiteralPath $publish -File | Where-Object {
        $_.Extension -ne '.pdb' -and $_.Name -notin @('av_libglesv2.dll', 'Microsoft.Web.WebView2.Core.xml')
    })
    foreach ($file in $desktopFiles) { Copy-Item -LiteralPath $file.FullName -Destination $package -Force }
    Copy-Item -LiteralPath "target/release/ufd$executableSuffix" -Destination (Join-Path $package "ufd-cli$executableSuffix") -Force
    if ($executableSuffix) {
        Copy-Item -LiteralPath 'target/release/ufd-boost.exe','target/release/ufd-inspect.exe' -Destination $package -Force
        if ((Get-FileHash -LiteralPath (Join-Path $package 'ufd-inspect.exe')).Hash -ne $inspectorHash) {
            throw 'Packaged worker differs from the pinned inspection worker'
        }
    }
    $documents = @('README.md', 'RELEASE-NOTES.md', 'LICENSE', 'USAGE-POLICY.md', 'USAGE-POLICY.en.md', 'USAGE-POLICY.fr.md')
    foreach ($name in $documents) { Copy-Item -LiteralPath $name -Destination $package -Force }
    $extension = Join-Path $package 'browser-extension'
    New-Item -ItemType Directory -Path $extension -Force | Out-Null
    foreach ($file in (Get-ChildItem -LiteralPath 'browser-extension' -File)) { Copy-Item -LiteralPath $file.FullName -Destination $extension -Force }
    $extensionLocales = foreach ($locale in @('zh_CN', 'en', 'fr')) {
        $relative = "browser-extension/_locales/$locale/messages.json"
        $destination = Join-Path $package $relative
        New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
        Copy-Item -LiteralPath $relative -Destination $destination -Force
        $relative
    }

    $metadataArgs = @('metadata', '--locked', '--format-version', '1', '--filter-platform', $hostTriple)
    if ($Offline) { $metadataArgs += '--offline' }
    $metadataText = & cargo @metadataArgs
    if ($LASTEXITCODE -ne 0) { throw 'Reading Cargo supply-chain metadata failed' }
    $metadata = $metadataText | ConvertFrom-Json
    $included = [System.Collections.Generic.HashSet[string]]::new()
    foreach ($node in $metadata.resolve.nodes) { $null = $included.Add($node.id) }
    $components = foreach ($dependency in ($metadata.packages | Sort-Object name, version)) {
        if ($dependency.source -and $included.Contains($dependency.id)) {
            [ordered]@{ type = 'library'; name = $dependency.name; version = $dependency.version; purl = "pkg:cargo/$($dependency.name)@$($dependency.version)"; licenses = @(@{ expression = $dependency.license }) }
        }
    }
    $parserNotices = [Text.StringBuilder]::new()
    foreach ($name in @('tree-sitter', 'tree-sitter-javascript', 'tree-sitter-language')) {
        $crate = $metadata.packages | Where-Object { $_.name -eq $name -and $included.Contains($_.id) } | Select-Object -First 1
        if (-not $crate) { throw "Missing locked parser dependency $name" }
        $crateRoot = Split-Path -Parent $crate.manifest_path
        [void]$parserNotices.AppendLine("$name $($crate.version)")
        # The tree-sitter crate excludes its root LICENSE from its published archive.
        $licenses = if ($name -eq 'tree-sitter') { @((Join-Path $PSScriptRoot 'licenses/tree-sitter-0.25.10.txt'), (Join-Path $crateRoot 'src/unicode/LICENSE')) } else { @(Join-Path $crateRoot 'LICENSE') }
        foreach ($license in $licenses) { [void]$parserNotices.AppendLine([IO.File]::ReadAllText($license)) }
    }
    [IO.File]::WriteAllText((Join-Path $package 'NativeParser-Notices.txt'), $parserNotices.ToString(), [Text.UTF8Encoding]::new($false))
    $rustNotices = [Text.StringBuilder]::new()
    $licenseDigests = [System.Collections.Generic.HashSet[string]]::new()
    [void]$rustNotices.AppendLine([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'licenses/librqbit-NOTICE.txt')))
    foreach ($dependency in ($metadata.packages | Sort-Object name, version)) {
        if (-not $dependency.source -or -not $included.Contains($dependency.id)) { continue }
        [void]$rustNotices.AppendLine("$($dependency.name) $($dependency.version) ($($dependency.license))")
        $crateRoot = Split-Path -Parent $dependency.manifest_path
        $licenseFiles = @(Get-ChildItem -LiteralPath $crateRoot -File |
            Where-Object { $_.Name -match '^(license|notice|copying)([._-].*)?$' } | Sort-Object Name)
        if ($dependency.name -eq 'aws-lc-sys') {
            $licenseFiles += Get-Item -LiteralPath (Join-Path $crateRoot 'aws-lc/LICENSE')
        }
        foreach ($file in $licenseFiles) {
            $hash = (Get-FileHash -LiteralPath $file.FullName).Hash
            if ($licenseDigests.Add($hash)) {
                [void]$rustNotices.AppendLine([IO.File]::ReadAllText($file.FullName))
            } else {
                [void]$rustNotices.AppendLine("See matching license SHA-256 $hash.")
            }
            [void]$rustNotices.AppendLine("$($file.Name) SHA-256 $hash")
        }
        [void]$rustNotices.AppendLine()
    }
    [IO.File]::WriteAllText((Join-Path $package 'Rust-ThirdPartyNotices.txt'), $rustNotices.ToString(), [Text.UTF8Encoding]::new($false))
    $assets = Get-Content desktop/obj/project.assets.json -Raw | ConvertFrom-Json
    $framework = $assets.project.frameworks.PSObject.Properties.Name | Select-Object -First 1
    $deps = Get-Content -LiteralPath "desktop/bin/Release/$framework/$rid/UFD.deps.json" -Raw | ConvertFrom-Json
    $runtimeGraph = $deps.targets.PSObject.Properties[$deps.runtimeTarget.name].Value
    $notices = [Text.StringBuilder]::new()
    $licenseTexts = [System.Collections.Generic.HashSet[string]]::new()
    $desktopLibraries = $deps.libraries.PSObject.Properties | Where-Object {
        # The Core assembly is listed separately as a manual reference from the WebView2 package.
        $_.Value.type -ne 'project' -and $_.Name -notlike 'Avalonia.Angle.Windows.Natives/*' -and
        $_.Name -notlike 'Microsoft.Web.WebView2.Core/*'
    }
    $components += foreach ($item in $desktopLibraries) {
        $name, $revision = ($item.Name -replace '^runtimepack\.', '') -split '/', 2
        $entry = [ordered]@{ type='library'; name=$name; version=$revision; purl="pkg:nuget/$name@$revision" }
        $relative = $name.ToLowerInvariant() + '/' + $revision
        $pkgRoot = $assets.packageFolders.PSObject.Properties.Name | ForEach-Object { Join-Path $_ $relative } | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        if (-not $pkgRoot) { throw "Missing restored desktop dependency $name" }
        # Incremental dotnet publish can leave only the bundle in the publish directory.
        # Resolve the native companions from the actual runtime graph and locked packages.
        $nativeFiles = $runtimeGraph.PSObject.Properties[$item.Name].Value.native
        if ($item.Value.type -eq 'package' -and $nativeFiles) {
            foreach ($native in $nativeFiles.PSObject.Properties.Name) {
                if ($native.EndsWith('.pdb')) { continue }
                $sourceFile = Get-Item -LiteralPath (Join-Path $pkgRoot $native)
                Copy-Item -LiteralPath $sourceFile.FullName -Destination (Join-Path $package $sourceFile.Name) -Force
                if ($desktopFiles.Name -notcontains $sourceFile.Name) { $desktopFiles += $sourceFile }
            }
        }
        $specFile = Get-ChildItem -LiteralPath $pkgRoot -Filter '*.nuspec' -File | Select-Object -First 1
        $spec = [xml](Get-Content -LiteralPath $specFile.FullName -Raw)
        $meta = $spec.package.metadata
        [void]$notices.AppendLine("$name $revision")
        [void]$notices.AppendLine([string]$meta.copyright)
        if ($meta.license -and $meta.license.type -eq 'expression') {
            $expr = $meta.license.InnerText
            $entry.licenses = @(@{ expression = $expr })
            [void]$notices.AppendLine("License: $expr")
        }
        foreach ($file in (Get-ChildItem -LiteralPath $pkgRoot -File | Where-Object { $_.Name -match '^(license|notice|third-party-notices)(\.txt|\.md)?$' })) {
            $digest = (Get-FileHash -LiteralPath $file.FullName).Hash
            if ($licenseTexts.Add($digest)) { [void]$notices.AppendLine([IO.File]::ReadAllText($file.FullName)) }
        }
        [void]$notices.AppendLine()
        $entry
    }
    [IO.File]::WriteAllText((Join-Path $package 'Desktop-ThirdPartyNotices.txt'), $notices.ToString(), [Text.UTF8Encoding]::new($false))
    $sbom = [ordered]@{
        bomFormat = 'CycloneDX'; specVersion = '1.5'; version = 1
        metadata = [ordered]@{ component = [ordered]@{
            type = 'application'; name = 'Ultrafast Download'; version = $version
            author = 'TheTXSY'
            licenses = @(@{ license = @{ name = 'UFD Attribution License 1.0' } })
        } }
        components = @($components)
    }
    $utf8 = [Text.UTF8Encoding]::new($false)
    [IO.File]::WriteAllText((Join-Path $package 'sbom.cdx.json'), ($sbom | ConvertTo-Json -Depth 12), $utf8)
    $lockHash = (Get-FileHash -LiteralPath 'Cargo.lock' -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText((Join-Path $package 'BUILD.txt'), "$(rustc --version)`nDesktop SDK $(& $DotNet --version)`nTarget $hostTriple`nCargo.lock SHA-256 $lockHash`n", $utf8)

    $allowed = $documents + @('BUILD.txt', 'SHA256SUMS', 'sbom.cdx.json', 'Desktop-ThirdPartyNotices.txt', 'NativeParser-Notices.txt', 'Rust-ThirdPartyNotices.txt')
    $allowed += $desktopFiles.Name
    $allowed += "ufd-cli$executableSuffix"
    if ($executableSuffix) { $allowed += @('ufd-boost.exe', 'ufd-inspect.exe') }
    $allowed += @(Get-ChildItem -LiteralPath 'browser-extension' -File | ForEach-Object { 'browser-extension/' + $_.Name })
    $allowed += $extensionLocales
    $files = $allowed | Sort-Object
    $lines = foreach ($relative in $files | Where-Object { $_ -ne 'SHA256SUMS' }) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $package $relative) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $relative"
    }
    [IO.File]::WriteAllText((Join-Path $package 'SHA256SUMS'), ($lines -join "`n") + "`n", $utf8)

    Add-Type -AssemblyName System.IO.Compression
    $archivePath = Join-Path $dist "$label.zip"
    $stream = [IO.File]::Open($archivePath, [IO.FileMode]::Create)
    try {
        $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create, $true)
        try {
            foreach ($relative in $files) {
                $entry = $zip.CreateEntry("$label/$relative", [IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime = [DateTimeOffset]::new(2000, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
                $destination = $entry.Open()
                $source = [IO.File]::OpenRead((Join-Path $package $relative))
                try { $source.CopyTo($destination) } finally { $source.Dispose(); $destination.Dispose() }
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }
    $archive = Get-Item -LiteralPath $archivePath
    Write-Output "$($archive.FullName) ($($archive.Length) bytes)"
    Write-Output "SHA-256 $((Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant())"
} finally {
    Pop-Location
}
