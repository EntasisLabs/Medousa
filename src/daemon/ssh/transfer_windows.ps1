# This command is constant for a given build. Authenticate the fixed helper
# before compiling it. The following request frame is data only.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$src = [Console]::OpenStandardInput()
$dst = [Console]::OpenStandardOutput()
try {
    $code = New-Object byte[] __LENGTH__
    $offset = 0
    while ($offset -lt $code.Length) {
        $n = $src.Read($code, $offset, $code.Length - $offset)
        if (!$n) { throw 'short helper' }
        $offset += $n
    }
    $hash = [Security.Cryptography.SHA256]::Create().ComputeHash($code)
    if ([BitConverter]::ToString($hash).Replace('-', '') -ne '__SHA256__') { throw 'helper mismatch' }
    Add-Type -TypeDefinition ([Text.Encoding]::UTF8.GetString($code))
    $line = New-Object Text.StringBuilder
    while (($b = $src.ReadByte()) -ne 10) {
        if ($b -lt 0 -or $line.Length -ge 8192) { throw 'bad header' }
        [void]$line.Append([char]$b)
    }
    $r = ConvertFrom-Json -InputObject ($line.ToString())
    $size = if ($null -eq $r.size_bytes) { -1 } else { [long]$r.size_bytes }
    [MedousaTransfer]::Run($src, $dst, $r.path, $r.direction, $size, $r.sha256, $r.restricted)
    exit 0
} catch {
    # A broken connection after publication must never look like rejection.
    if (-not ('MedousaTransfer' -as [type]) -or -not [MedousaTransfer]::Published) {
        $dst.Write([byte[]](78,79,10), 0, 3)
        $dst.Flush()
    }
    exit 1
}
