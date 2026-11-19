# 提示词库单栏布局实施计划

目标：按用户要求移除主页右侧常驻详情，合并复制、新建和导出入口，保留全文查看与变量复制能力。

设计依据：unslop by Damir Sokolovsky (@heydamir), CC BY 4.0。保留项目配色与系统字体；去掉统计装饰块，统一 4px 间距，强调内容与唯一行内复制入口。

- [x] 在 PromptListPane 测试中先验证原位全文展开、单一复制入口、变量复制文案和独立编辑事件。
- [x] PromptListPane 改为宽列表；标题控制展开正文；行尾提供收藏、便签、编辑、复制和更多菜单中的删除。删除仍由主窗口确认。
- [x] MainWindow 移除 PromptDetailPane，变量填写使用共享 PdDialog 和 TemplateVariablesPanel；普通复制不改变展开状态。
- [x] DashboardStatCards 和 global.css 缩减统计区与装饰；检查 1024×700 和 1360×860 的可读性。
- [x] 同步 PRD、UI 规范、技术组件合同与受影响的交互测试。
- [x] 执行前端测试、类型检查、构建、格式检查，保存实际验收证据；原生未验证的平台明确标记。
