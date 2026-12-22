; 与 installer\installer.iss 共用入口，避免根目录旧脚本误打在线安装包。
#define InstallerDir AddBackslash(SourcePath) + "installer\"
#include "installer\installer.iss"
