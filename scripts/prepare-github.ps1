# One-time setup after GitHub CLI login. No push, commit, tag, publication,
# visibility change, secret replacement, or bundle opt-in.
[CmdletBinding()]
param([switch]$CreatePrivate, [switch]$SetSigningSecret)
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$previousHost=$env:GH_HOST
Push-Location -LiteralPath $root
try {
    $env:GH_HOST='github.com'
    $gh=(Get-Command gh -CommandType Application -ErrorAction Stop).Source
    & $gh auth status --hostname github.com *> $null
    if($LASTEXITCODE -ne 0){throw 'Run gh auth login --hostname github.com --web first'}
    $owner=& $gh api --hostname github.com user --jq .login
    if($LASTEXITCODE -ne 0 -or $owner -cnotmatch '^[A-Za-z0-9][A-Za-z0-9-]{0,38}$'){throw 'Invalid account'}
    $project="$owner/pc-diag"
    $repo="github.com/$project"
    $origin="https://github.com/$project.git"
    $remotes=@(git remote)
    if($LASTEXITCODE -ne 0){throw 'Missing local Git repository'}
    if($remotes -contains 'origin'){
        $local=@(git remote get-url --all origin)
        if ($LASTEXITCODE -ne 0 -or $local.Count -ne 1){throw 'Expected one fetch URL for origin'}
        $push=@(git remote get-url --push --all origin)
        if ($LASTEXITCODE -ne 0 -or $push.Count -ne 1){throw 'Expected one push URL for origin'}
        foreach($url in @($local[0],$push[0])){
            if ($url -notin @($origin,"https://github.com/$project","git@github.com:$project.git")){throw 'Unexpected origin. Check manually.'}
        }
    }
    $source=Join-Path $root 'crates/diag-model/src/update.rs'
    $example=Join-Path $root 'config.example.toml'
    $rust=[IO.File]::ReadAllText($source)
    $template=[IO.File]::ReadAllText($example)
    $needle='const RELEASE_OWNER: &str = "";'
    $bound='const RELEASE_OWNER: &str = "'+$owner+'";'
    $exampleBound='repo_owner = "'+$owner+'"'
    if((!$rust.Contains($needle) -and !$rust.Contains($bound)) -or (!$template.Contains('repo_owner = ""') -and !$template.Contains($exampleBound))){
        throw 'Repository identity already configured for a different user'
    }
    if($CreatePrivate){
        if($remotes.Count -gt 0){throw 'Remote already configured. Omit -CreatePrivate.'}
        & $gh repo create $project --private
        if($LASTEXITCODE -ne 0){throw 'Cannot create private repository'}
    }
    $info=& $gh repo view $repo --json nameWithOwner,visibility,defaultBranchRef,url |ConvertFrom-Json
    if($LASTEXITCODE -ne 0 -or $info.nameWithOwner -cne $project -or $info.url -cne "https://github.com/$project"){throw 'Repository mismatch'}
    if($remotes -notcontains 'origin'){
        git remote add origin $origin
        if ($LASTEXITCODE -ne 0){throw 'Cannot bind local origin'}
    }
    if ($rust.Contains($needle)) { [IO.File]::WriteAllText($source,$rust.Replace($needle,$bound)) }
    if ($template.Contains('repo_owner = ""')) { [IO.File]::WriteAllText($example,$template.Replace('repo_owner = ""',$exampleBound)) }
    $secret='UPDATE_SIGNING_PRIVATE_KEY'
    $names=@(& $gh secret list --repo $repo --json name --jq '.[].name')
    if($LASTEXITCODE -ne 0){throw 'Cannot verify repository secret names'}
    if($SetSigningSecret -and $names -notcontains $secret){
        # Cross-check every page of metadata before the first upload. Some
        # versions of gh secret list do not implement a page-size flag.
        $allNames=@(& $gh api --hostname github.com --paginate "repos/$project/actions/secrets?per_page=100" --jq '.secrets[].name')
        if($LASTEXITCODE -ne 0 -or $allNames -contains $secret){throw 'Cannot confirm signing secret is absent'}
        $keyDir=Join-Path $env:USERPROFILE '.pc-diag-signing'
        $key=Join-Path $keyDir 'update_ed25519.key'
        $pub=Join-Path $keyDir 'update_ed25519.pub'
        foreach($item in @($keyDir,$key,$pub)){
            if ((Get-Item -LiteralPath $item -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Unexpected key location'}
        }
        $public=[IO.File]::ReadAllText($pub).Trim()
        if($public -cnotmatch '^[0-9a-f]{64}$' -or !([IO.File]::ReadAllText((Join-Path $root 'crates/diag-updater/src/keys.rs'))).Contains('"'+$public+'"')){throw 'Wrong public key'}
        # Feed stdin directly. Never load the private file into PowerShell
        # text, terminal output, a process argument or an environment variable.
        $start=[Diagnostics.ProcessStartInfo]::new($gh)
        $start.UseShellExecute=$false
        $start.RedirectStandardInput=$true
        $start.CreateNoWindow=$true
        foreach($arg in @('secret','set',$secret,'--repo',$repo)){$start.ArgumentList.Add($arg)}
        $stream=[IO.File]::OpenRead($key)
        try {
            if($stream.Length -ne 64){throw 'Unexpected key file format'}
            $proc=[Diagnostics.Process]::Start($start)
            try {
                try{$stream.CopyTo($proc.StandardInput.BaseStream)}finally{$proc.StandardInput.Close()}
                $proc.WaitForExit()
                if($proc.ExitCode -ne 0){throw 'Secret upload failed'}
            }finally{$proc.Dispose()}
        }finally{$stream.Dispose()}
        $names=@(& $gh secret list --repo $repo --json name --jq '.[].name')
        if($LASTEXITCODE -ne 0 -or $names -notcontains $secret){throw 'Secret not confirmed'}
    }
    $bundle=& $gh variable list --repo $repo --json name,value --jq '.[] | select(.name=="BUNDLE_PAWNIO") | .value'
    if($LASTEXITCODE -ne 0){throw 'Unable to check BUNDLE_PAWNIO'}
    $branch=if ($info.defaultBranchRef) {$info.defaultBranchRef.name} else {'(empty repository)'}
    "$project $($info.visibility) default=$branch"
    "$secret present="+($names -contains $secret)
    "BUNDLE_PAWNIO enabled="+($bundle -eq 'true')
} finally {
    $env:GH_HOST=$previousHost
    Pop-Location
}
