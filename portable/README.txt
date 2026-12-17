SakuGame 便携版使用说明

1. 把整个文件夹放到外接硬盘上，保持以下文件在同一目录：
   - SakuGame.exe
   - SakuGame-Portable.cmd
   - portable.flag

2. 双击 SakuGame-Portable.cmd 启动（不要直接双击 exe）。
   启动器会做两件事：
   - 把启动器所在盘的根目录映射为 Z:
   - 让程序把数据库写到同目录的 SakuData 文件夹
   如果 Z: 已被占用，请编辑 cmd 里的盘符，并同步修改游戏库路径。

3. 首次启动后在游戏库/仓库设置中添加 Z:\Game（按实际游戏目录调整）。
   之后所有路径都用 Z:\ 开头，换一台电脑通过启动器打开仍然有效。

4. 游戏库分类、截图、存档仍在原外接硬盘上；
   SakuData 里是 SakuGame 自己的 SQLite 数据和 WebView 缓存，
   不同电脑之间要保持这份数据一致。

5. 这是从开源仓库自建的修改版，未签名；Windows 可能提示未知发布者。
   请只运行你信任的构建产物，并遵守 SakuGame 的 AGPL-3.0 许可证。
