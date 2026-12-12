# Run only in the disposable release checkout. Older tags declare win-x64 only.
$ErrorActionPreference = 'Stop'
$cpu = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
$rid = if ($IsMacOS) { "osx-$cpu" } elseif ($IsLinux) { "linux-$cpu" } else { throw 'Expected macOS or Linux' }
$project = 'desktop/Ufd.Desktop.csproj'
$lock = 'desktop/packages.lock.json'
$pinned = (Get-Content $lock -Raw | ConvertFrom-Json -AsHashtable).dependencies
$xml = Get-Content $project -Raw
$xml.Replace('<RuntimeIdentifiers>win-x64</RuntimeIdentifiers>', "<RuntimeIdentifiers>$rid</RuntimeIdentifiers>") | Set-Content $project
dotnet restore $project -r $rid -p:SelfContained=true --force-evaluate
if ($LASTEXITCODE) { throw "Restore failed for $rid" }
# The RID-specific asset list can differ, but package identities must not drift.
$resolved = (Get-Content $lock -Raw | ConvertFrom-Json -AsHashtable).dependencies
foreach ($group in $resolved.Values) {
    foreach ($name in $group.Keys) {
        $pkg = $group[$name]
        $match = $false
        foreach ($original in $pinned.Values) {
            if ($original.Contains($name) -and $original[$name].resolved -eq $pkg.resolved -and
                $pkg.contentHash -and $original[$name].contentHash -ceq $pkg.contentHash) {
                $match = $true
                break
            }
        }
        if (!$match) { throw "Unpinned dependency $name $($pkg.resolved) on $rid" }
    }
}
