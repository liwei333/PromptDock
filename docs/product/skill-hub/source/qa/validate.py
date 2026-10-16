from pathlib import Path
from playwright.sync_api import sync_playwright
import json,re,hashlib,time,shutil
root=Path(__file__).resolve().parents[1]; html=(root/'PromptDock_Skill_Hub_UI.html').read_text()
results=[];errors=[];network=[]
def check(name,condition,details=''):
 results.append({'name':name,'passed':bool(condition),'details':details})
 if not condition: raise AssertionError(name+': '+str(details))
with sync_playwright() as p:
 browser_path=shutil.which('chromium') or shutil.which('chromium-browser') or shutil.which('google-chrome')
 browser=p.chromium.launch(headless=True,**({'executable_path':browser_path} if browser_path else {}))
 page=browser.new_page(viewport={'width':1440,'height':820})
 page.on('pageerror',lambda e:errors.append(str(e)))
 page.on('request',lambda r:network.append(r.url))
 page.set_content(html,wait_until='load')
 # Canonical data invariants across every supported demo filter combination.
 aggregation=page.evaluate('''() => {
 let checks=0, failures=[];
 for(const range of ['today','7','30','all'])for(const agent of ['all',...agents.map(x=>x.id)])for(const skill of ['all',...skills.map(x=>x.id)])for(const workspace of ['all','全局','SafeImport'])for(const source of ['all','Hook 已验证','结构化日志','手动导入日志']){
   const f=context({range,agent,skill,workspace,source}),b=periodBounds(f),ev=events.filter(e=>e.confirmed && e.date>=b.start && e.date<=b.end && ['agent','skill','workspace','source'].every(k=>f[k]==='all'||e[k]===f[k]));
   const count=queryEvents(f).length;
   const rows=scopeSkills(f).map(s=>queryEvents(withContext(f,{skill:s.id})).length).reduce((a,b)=>a+b,0);
   const cols=scopeAgents(f).map(a=>queryEvents(withContext(f,{agent:a.id})).length).reduce((a,b)=>a+b,0);
   const matrix=scopeSkills(f).flatMap(s=>scopeAgents(f).map(a=>usageState(f,{skill:s.id,agent:a.id}).count||0)).reduce((a,b)=>a+b,0);
   const day=dailySeries(f).reduce((a,b)=>a+b.value,0);
   const pr=periodBounds(f,true),prev=events.filter(e=>e.confirmed&&e.date>=pr.start&&e.date<=pr.end&&['agent','skill','workspace','source'].every(k=>f[k]==='all'||e[k]===f[k])).length;
   const comp=comparison(f),st=usageState(f);
   if(ev.length!==count||count!==rows||count!==cols||count!==matrix||count!==day||(comp.previous!==null&&comp.previous!==prev)||(st.state==='uncollected'&&st.count!==null)) failures.push(f);
   checks++;
 }
 return {checks,failures,eventCount:events.length,c7:queryEvents(context({range:'7'})).length,c30:queryEvents(context({range:'30'})).length};
}''')
 check('1680组筛选：总数/排行/Agent/矩阵/逐日/上一周期对账',aggregation['checks']==1680 and not aggregation['failures'],aggregation)
 for size in [(1440,820),(1280,760)]:
  page.set_viewport_size({'width':size[0],'height':size[1]})
  page.evaluate("closeModal();clearAnalysis();switchPage('library')")
  check(f'{size}84px图标栏',page.locator('.rail').bounding_box()['width']==84)
  tb=page.locator('.titlebar').bounding_box();check(f'{size}标题栏横跨窗口',tb['x']==0 and tb['width']==size[0])
  page.screenshot(path=str(root/f'qa/library_{size[0]}.png'))
  for tab in ['overview','files','agents','usage','versions']:
   page.evaluate(f"setDetailTab('{tab}')")
   check(f'{size}Skill详情{tab}',page.locator('.detail-scroll').count()==1)
  for section in ['analysis','agents','sync']:
   page.evaluate(f"switchPage('{section}')")
   check(f'{size}{section}没有页面横向溢出',page.evaluate('document.documentElement.scrollWidth<=window.innerWidth'))
   page.screenshot(path=str(root/f'qa/{section}_{size[0]}.png'))
   if section=='analysis':
    m=page.locator('.analysis-scroll').evaluate('(e)=>({c:e.clientHeight,s:e.scrollHeight,o:getComputedStyle(e).overflowY})')
    page.locator('.analysis-scroll').evaluate('(e)=>e.scrollTop=e.scrollHeight')
    check(f'{size}分析区可滚动到底',m['c']>100 and m['o']=='auto' and page.locator('.analysis-scroll').evaluate('(e)=>e.scrollTop+e.clientHeight>=e.scrollHeight-2'),m)
    page.screenshot(path=str(root/f'qa/analysis_bottom_{size[0]}.png'))
 page.set_viewport_size({'width':1440,'height':820});page.evaluate("clearAnalysis();switchPage('analysis')")
 page.locator('#aAgent').select_option('workbuddy')
 check('WorkBuddy总量未采集', '未采集' in page.locator('[data-kpi="analysis-total"]').inner_text())
 check('Agent单选只显示一列',page.locator('.usage-matrix th[data-agent]').count()==1)
 page.locator('#aSkill').select_option('frontend-design')
 check('Skill单选只显示一行',page.locator('.usage-matrix tr[data-skill]').count()==1)
 page.locator('.heat').first.click()
 check('未采集下钻不绘制零曲线',page.locator('#activityPanel .chart').count()==0 and '未采集' in page.locator('#activityPanel').inner_text())
 states=page.evaluate("({zero:usageState(context({agent:'codex',skill:'shopify-csv-validation'})).state,unknown:usageState(context({agent:'workbuddy'})).state,notdeployed:usageState(context({agent:'codex',skill:'test-driven-development'})).state,excluded:usageState(context({agent:'claude'}),{agent:'codex'}).state})")
 check('五类状态可区分',states=={'zero':'zero','unknown':'uncollected','notdeployed':'not_deployed','excluded':'excluded'},states)
 page.evaluate("filterContext={...context({range:'30',agent:'all',workspace:'SafeImport',source:'Hook 已验证'})};page='agents';agentSelected='codex';render()")
 page.locator('.agent-skill-table tr[data-skill="frontend-design"] .inline').click()
 ctx=page.evaluate('({filter:filterContext,pair:activityFilter,page})')
 check('Agent表详情实际下钻并保留上下文',ctx['page']=='analysis' and ctx['pair']=={'agent':'codex','skill':'frontend-design'} and ctx['filter']['workspace']=='SafeImport' and ctx['filter']['source']=='Hook 已验证' and ctx['filter']['range']=='30',ctx)
 check('组合详区可见',page.locator('#activityPanel').is_visible())
 # Baseline candidate and new intelligent workflows.
 page.evaluate("clearAnalysis();switchPage('library');openTask('task-demo-001')")
 check('预置候选允许审核',page.locator('#reviewConfirm').count()==1)
 page.screenshot(path=str(root/'qa/review_1440.png'))
 page.evaluate("closeModal();openEvaluation('frontend-design')")
 check('评测用例汇总由用例计算',page.evaluate("caseTotals(evalRuns[0],'before').pass===4&&caseTotals(evalRuns[0],'after').pass===6"))
 page.screenshot(path=str(root/'qa/evaluation_1440.png'))
 page.get_by_role('button',name='模拟用例口径变化').click()
 check('测试集变化有不可比较说明','不可直接比较' in page.locator('.modal').inner_text())
 page.evaluate("openTask('task-demo-001')")
 page.locator('#reviewConfirm').check();page.get_by_role('button',name='批准候选（演示）').click()
 check('不可比报告不放行',page.evaluate("tasks[0].status==='review'"))
 page.evaluate("evalRuns[0].suiteHash=evalRuns[0].baseSuiteHash;closeModal();openTaskComposer('systematic-debugging')")
 page.locator('#taskGoal').fill('仅检查，不修改 <img src=x onerror=alert(1)>')
 page.locator('#taskScope').select_option('read');page.locator('#taskConsent').check()
 page.get_by_role('button',name='生成委托任务（演示）').click()
 check('任务文案不执行HTML',page.locator('.modal img').count()==0)
 page.get_by_role('button',name='载入只读报告样例').click();page.wait_for_timeout(800)
 check('只读任务不可应用',page.evaluate("tasks[0].status==='reported'") and page.get_by_role('button',name='批准候选（演示）').count()==0)
 page.evaluate("closeModal();openTaskComposer('skill-creator');setDraftMode('api')")
 check('API默认关闭显示阻止原因','API 演示配置未启用' in page.locator('.modal').inner_text())
 page.evaluate('openSmartSettings()');page.locator('#providerModel').fill('demo-model');page.locator('#providerName').fill('本地演示服务')
 check('原型不接收Key',page.locator('.secure-placeholder').is_disabled())
 page.get_by_role('button',name='保存并启用演示配置').click()
 page.evaluate("openTaskComposer('skill-creator');setDraftMode('api')")
 page.locator('#taskGoal').fill('检查格式与引用');page.locator('#taskConsent').check();page.get_by_role('button',name='建立 API 任务（演示）').click()
 check('API只建立草稿不伪报运行',page.evaluate("tasks[0].mode==='api'&&tasks[0].status==='draft'"))
 page.get_by_role('button',name='模拟执行失败').click();page.wait_for_timeout(800)
 check('失败有明确状态',page.evaluate("tasks[0].status==='failed'"))
 page.get_by_role('button',name='返回等待状态').click();page.get_by_role('button',name='载入候选结果样例').click();page.wait_for_timeout(800)
 page.locator('#reviewConfirm').check();page.get_by_role('button',name='批准候选（演示）').click();page.get_by_role('button',name='预览应用到中央仓库').click();page.locator('#applyConfirm').check();page.get_by_role('button',name='模拟应用候选').click()
 check('应用独立确认且修订更新',page.evaluate("tasks[0].status==='applied'&&getSkill('skill-creator').revision==='Rev 6'"))
 page.evaluate("closeModal();openTaskComposer('code-review')")
 page.locator('#taskGoal').fill('只生成候选');page.locator('#taskConsent').check();page.get_by_role('button',name='生成委托任务（演示）').click();page.get_by_role('button',name='载入候选结果样例').click();page.wait_for_timeout(800);page.get_by_role('button',name='模拟基线冲突').click()
 check('过期基线不显示应用入口',page.evaluate("tasks[0].status==='stale'") and page.get_by_role('button',name='预览应用到中央仓库').count()==0)
 # Assignment matrix and desired vs observed separation.
 page.evaluate("closeModal();openAssignmentMatrix()")
 before=page.evaluate('({n:events.length, deployed:deployedPairs.size})')
 page.locator('.assign-grid input').last.check()
 check('分配只改变意向',page.evaluate('events.length')==before['n'] and page.evaluate('deployedPairs.size')==before['deployed'])
 page.get_by_role('button',name='预览部署计划').click();check('部署预览保留安全说明','三方哈希' in page.locator('.modal').inner_text())
 page.evaluate('closeModal();openAssignmentMatrix()');page.get_by_role('button',name='登记项目').click();page.locator('#projectName').fill('测试项目');page.locator('#projectPath').fill('/Users/demo/Test');page.get_by_role('button',name='保存演示项目').click();check('项目登记演示可用','测试项目' in page.locator('.modal').inner_text())
 page.screenshot(path=str(root/'qa/assignment_1440.png'))
 page.evaluate("closeModal();openEvaluation('shopify-csv-validation');openEvalPlan('shopify-csv-validation')")
 page.locator('#evalConsent').check();page.get_by_role('button',name='载入评测样例').click()
 check('管理评测不写真实events',page.evaluate('events.length')==aggregation['eventCount'])
 # Focus and copying edge cases.
 page.evaluate("closeModal();switchPage('library')");page.locator('#smartSettingsBtn').focus();page.locator('#smartSettingsBtn').click()
 attrs=page.locator('.modal').evaluate('(e)=>({id:e.getAttribute("aria-labelledby"),title:document.getElementById(e.getAttribute("aria-labelledby"))?.textContent})')
 check('Modal有可访问标题',bool(attrs['id'] and attrs['title']))
 page.evaluate('modalFocusable(document.querySelector(".modal")).at(-1).focus()');page.keyboard.press('Tab');check('Modal末尾Tab循环',page.evaluate('document.activeElement===modalFocusable(document.querySelector(".modal"))[0]'))
 page.keyboard.press('Shift+Tab');check('Modal反向Tab循环',page.evaluate('document.activeElement===modalFocusable(document.querySelector(".modal")).at(-1)'))
 page.keyboard.press('Escape');check('Modal关闭焦点恢复',page.evaluate('document.activeElement.id')=='smartSettingsBtn')
 page.evaluate("openOptimize('frontend-design');document.execCommand=()=>false;Object.defineProperty(navigator,'clipboard',{value:undefined,configurable:true});")
 page.locator('#optGoal').fill('手工复制校验');page.get_by_role('button',name='复制优化提示词',exact=True).click();page.wait_for_timeout(150)
 check('复制失败保留手工文本',page.locator('#manualCopy').count()==1 and '手工复制校验' in page.locator('#manualCopy').input_value())
 page.evaluate("closeModal();openOptimize('frontend-design');document.execCommand=()=>true")
 page.get_by_role('button',name='复制优化提示词',exact=True).click();page.wait_for_timeout(100);check('复制成功后才关闭',page.locator('.modal').count()==0)
 # New browsing context, equivalent to a fresh page; document.write retains JS globals.
 page.close()
 page=browser.new_page(viewport={'width':1440,'height':820})
 page.on('pageerror',lambda e:errors.append(str(e)))
 page.on('request',lambda r:network.append(r.url))
 page.set_content(html,wait_until='load');page.evaluate("openTaskComposer('frontend-design')");page.screenshot(path=str(root/'qa/task_1440.png'))
 page.set_viewport_size({'width':1280,'height':760});page.screenshot(path=str(root/'qa/task_1280.png'))
 page.evaluate("closeModal();openSmartSettings()");page.screenshot(path=str(root/'qa/settings_1280.png'))
 check('无JavaScript运行错误',not errors,errors)
 check('无网络或远程资源请求',not network,network)
 check('无业务localStorage或eval',not re.search(r'localStorage\s*\.|\beval\s*\(|new\s+Function\s*\(',html))
 check('不存在Skill创建函数',not re.search(r'function\s+(openNew|createSkill)\s*\(',html))
 browser.close()
result={'passed':sum(r['passed'] for r in results),'failed':sum(not r['passed'] for r in results),'results':results,'aggregation':aggregation,'javascriptErrors':errors,'networkRequests':network,'method':'Linux Chromium + Playwright set_content; file:// navigation is blocked by environment policy, not tested directly. No native Tauri or real model/Agent executions.', 'html_sha256':hashlib.sha256(html.encode()).hexdigest()}
(root/'qa/results.json').write_text(json.dumps(result,ensure_ascii=False,indent=2))
print(json.dumps({'passed':result['passed'],'failed':result['failed'],'combos':aggregation['checks'],'events':aggregation['eventCount'],'errors':errors},ensure_ascii=False))
