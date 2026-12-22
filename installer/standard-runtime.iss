{ 在覆盖旧程序前完成依赖检查，保留既有完整版安装的可用专用运行时。 }
function ExistingLocalRuntime: Boolean;
var
  Dir, Version: String;
  Parsed: Int64;
begin
  Dir := ExpandConstant('{app}\LingYu.WebView2');
  Result := FileExists(Dir + '\use-local') and
    GetVersionNumbersString(Dir + '\msedgewebview2.exe', Version) and
    StrToVersion(Version, Parsed) and
    (ComparePackedVersion(Parsed, PackVersionComponents(MinBrowserMajor, 0, 0, 0)) >= 0) and
    RuntimeReady(Dir, Version);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Bootstrap, PreviousText: String;
  ExitCode, Attempt: Integer;
begin
  Result := '';
  UseLocal := not HasSystemRuntime;
  if not UseLocal then Exit;
  if ExistingLocalRuntime then begin
    Log('WebView2: reusing the local runtime from an earlier offline installation');
    Exit;
  end;
  PreviousText := WizardForm.PreparingLabel.Caption;
  WizardForm.PreparingLabel.Caption := '正在从微软下载并安装 WebView2，请保持联网…';
  try
    try
      ExtractTemporaryFile('{#Bootstrapper}');
      Bootstrap := ExpandConstant('{tmp}\{#Bootstrapper}');
      if CompareText(GetSHA256OfFile(Bootstrap), '{#BootstrapperHash}') <> 0 then begin
        Result := 'WebView2 引导程序校验失败。请从灵屿官网重新下载安装包。';
        Exit;
      end;
      if Exec(Bootstrap, '/silent /install', '', SW_HIDE, ewWaitUntilTerminated, ExitCode) then
        Log('WebView2 setup returned ' + IntToStr(ExitCode))
      else
        Log('WebView2 setup could not start: ' + IntToStr(ExitCode));
      for Attempt := 1 to 8 do begin
        UseLocal := not HasSystemRuntime;
        if not UseLocal then Exit;
        Sleep(500);
      end;
    except
      Log(GetExceptionMessage);
    end;
    Result := '未能安装可用的 WebView2。请检查网络后重试，或前往 https://www.island.sliyin.cn/#download 下载离线完整版。';
  finally
    WizardForm.PreparingLabel.Caption := PreviousText;
  end;
end;
