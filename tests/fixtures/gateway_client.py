"""An actual ACP client for exercising Orochi's stdio gateway, including permission and cancellation."""
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import threading
import time

mode, binary, config, data, root = sys.argv[1:]
errors = []

def start():
    """One `orochi serve`, and what it writes, read by threads of its own."""
    global p, messages
    p = subprocess.Popen([binary, '--config', config, '--data-dir', data, '-C', root, 'serve'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
    messages = queue.Queue()

    def read(process=p, into=messages):
        try:
            for line in process.stdout:
                into.put(json.loads(line))  # Any stray stdout is a protocol failure.
        except Exception as e:
            into.put(e)
        into.put(EOFError())

    threading.Thread(target=read, daemon=True).start()
    threading.Thread(target=lambda process=p: errors.extend(process.stderr.readlines()), daemon=True).start()

start()

def send(value):
    p.stdin.write(json.dumps(dict(jsonrpc='2.0', **value))+'\n')
    p.stdin.flush()

def receive():
    value = messages.get(timeout=15)
    if isinstance(value, Exception):
        raise AssertionError(f'{value!r}: {errors}')
    return value

def rpc(id, method, params):
    send(dict(id=id,method=method,params=params))
    value=receive()
    assert value.get('id')==id,value
    return value

try:
    value=rpc(0,'session/new',{'cwd':root,'mcpServers':[]})
    assert 'error' in value,value
    caps = {"auth": {"terminal": True}} if mode.endswith("auth") else {}
    value=rpc(1,'initialize',{'protocolVersion':1,'clientCapabilities':caps,'clientInfo':{'name':'test','version':'1'}})
    assert value['result']['protocolVersion']==1,value
    methods=value['result'].get('authMethods',[])
    if caps:
        assert len(methods)==1 and methods[0]['type']=='terminal',methods
        assert methods[0]['args']==['--login'] and not methods[0].get('env'),methods
        assert 'command' not in methods[0],methods
    else:
        assert not methods,methods
    # A session is a thread in the conversation store, so it can be loaded again; and what
    # a client may put in a prompt does not depend on which harness the prompt is routed to.
    assert value['result']['agentCapabilities']['loadSession'] is True,value
    assert value['result']['agentCapabilities']['promptCapabilities']=={'image':True,'audio':False,'embeddedContext':True},value
    # A session's own MCP servers, where the test names some.
    servers=json.loads(os.environ.get('GATEWAY_MCP','[]'))
    value=rpc(2,'session/new',{'cwd':root,'mcpServers':servers})
    session=value['result']['sessionId']
    if mode=='load':
        # One selector: which harness takes the prompts, Orochi's own choice unless one is named.
        option=value['result']['configOptions'][0]
        assert (option['id'],option['currentValue'])==('harness','auto'),option
        assert [o['value'] for o in option['options']]==['auto','test'],option
        value=rpc(20,'session/set_config_option',{'sessionId':session,'configId':'harness','value':'nobody'})
        assert 'error' in value,value
        value=rpc(21,'session/set_config_option',{'sessionId':session,'configId':'harness','value':'test'})
        assert value['result']['configOptions'][0]['currentValue']=='test',value
    if mode.startswith('level-'):
        # Past `light` a prompt is a turn the thread's host runs: the console, not one pass.
        _,level,ending=mode.split('-')
        options={o['id']:o for o in value['result']['configOptions']}
        assert options['level']['currentValue']=='light',options
        assert [o['value'] for o in options['level']['options']]==['light','standard','thorough','persistent'],options
        value=rpc(30,'session/set_config_option',{'sessionId':session,'configId':'level','value':'deepest'})
        assert 'error' in value,value
        value=rpc(31,'session/set_config_option',{'sessionId':session,'configId':'level','value':level})
        assert [o['currentValue'] for o in value['result']['configOptions']]==['auto',level],value
        send(dict(id=32,method='session/prompt',params={'sessionId':session,'prompt':[{'type':'text','text':'Implement the fixture task'}]}))
        updates=[]; asked=0; cancelled=False
        while True:
            value=messages.get(timeout=90)
            if isinstance(value,Exception):
                raise AssertionError(f'{value!r}: {errors}')
            if value.get('method')=='session/request_permission':
                asked+=1
                outcome={'outcome':'selected','optionId':'allow'} if ending=='allow' else {'outcome':'cancelled'}
                send(dict(id=value['id'],result={'outcome':outcome}))
            elif value.get('method')=='session/update':
                updates.append(value['params']['update'])
                if ending=='cancel' and not cancelled:
                    cancelled=True
                    send(dict(method='session/cancel',params={'sessionId':session}))
            elif value.get('id')==32:
                break
            else:
                raise AssertionError(value)
        p.stdin.close()
        p.wait(timeout=20)
        if ending=='auth':
            assert value['error']['code']==-32000 and 'orochi login' in value['error']['message'],value
        print(json.dumps({'ok':True,'mode':mode,'response':value,'asked':asked,'updates':updates}))
        sys.exit(0)
    value=rpc(3,'session/prompt',{'sessionId':'unknown','prompt':[{'type':'text','text':'x'}]})
    assert 'error' in value,value
    send(dict(id=4,method='session/prompt',params={'sessionId':session,'prompt':[{'type':'text','text':'Implement the fixture task'}]}))
    if mode in ('cancel','disconnect'):
        deadline=time.monotonic()+10
        while not Path(root,'child.pid').exists():
            assert time.monotonic()<deadline,'backend never started'
            time.sleep(.02)
        if mode=='disconnect':
            p.stdin.close()
            p.wait(timeout=10)
            print(json.dumps({'ok':True,'mode':mode}))
            sys.exit(0)
        send(dict(method='session/cancel',params={'sessionId':session}))
    permission_seen=False
    streamed=False
    kinds=[]
    while True:
        value=receive()
        if value.get('method')=='session/request_permission':
            assert value['params']['sessionId']==session
            permission_seen=True
            assert mode in ('allow','deny')
            outcome={'outcome':'selected','optionId':'allow'} if mode=='allow' else {'outcome':'cancelled'}
            send(dict(id=value['id'],result={'outcome':outcome}))
        elif value.get('method')=='session/update':
            assert value['params']['sessionId']==session
            kinds.append(value['params']['update'])
            streamed=True
        elif value.get('id')==4:
            if mode=='auth':
                assert value['error']['code']==-32000 and 'orochi login' in value['error']['message'],value
                break
            reason=value['result']['stopReason']
            assert reason==('cancelled' if mode in ('deny','cancel') else 'end_turn'),value
            break
        else:
            raise AssertionError(value)
    if mode in ('allow','deny'):
        assert permission_seen
    if mode not in ('deny','cancel','auth'):
        assert streamed
        send(dict(id=5,method='session/prompt',params={'sessionId':session,'prompt':[{'type':'text','text':'Continue the same session'}]}))
        while True:
            value=receive()
            if value.get('method')=='session/request_permission':
                send(dict(id=value['id'],result={'outcome':{'outcome':'selected','optionId':'allow'}}))
            elif value.get('id')==5:
                assert value['result']['stopReason']=='end_turn',value
                break
    if mode=='load':
        # What the harness behind the session did reaches the client as what it was.
        seen=[u['sessionUpdate'] for u in kinds]
        for kind in ('agent_thought_chunk','plan','tool_call','tool_call_update','agent_message_chunk'):
            assert kind in seen,(kind,seen)
        first=next(u for u in kinds if u['sessionUpdate']=='tool_call')
        assert (first['toolCallId'],first['title'],first['kind'])==('t1','List fixture files','execute'),first
        done=next(u for u in kinds if u['sessionUpdate']=='tool_call_update' and u['toolCallId']=='t1')
        assert done['status']=='completed' and 'a.txt' in done['content'][0]['content']['text'],done
        plan=next(u for u in kinds if u['sessionUpdate']=='plan')
        assert [e['status'] for e in plan['entries']]==['completed','in_progress'],plan
        # Another process loads the session: the conversation is replayed and goes on.
        p.stdin.close()
        p.wait(timeout=10)
        start()
        rpc(10,'initialize',{'protocolVersion':1,'clientCapabilities':{},'clientInfo':{'name':'test','version':'1'}})
        value=rpc(11,'session/load',{'sessionId':'never-existed','cwd':root,'mcpServers':[]})
        assert 'error' in value,value
        send(dict(id=12,method='session/load',params={'sessionId':session,'cwd':root,'mcpServers':[]}))
        replayed=[]
        while True:
            value=receive()
            if value.get('id')==12:
                assert 'result' in value,value
                break
            assert value['params']['sessionId']==session,value
            replayed.append((value['params']['update']['sessionUpdate'],value['params']['update']['content']['text']))
        assert [kind for kind,_ in replayed]==['user_message_chunk','agent_message_chunk']*2,replayed
        assert replayed[0][1]=='Implement the fixture task' and replayed[2][1]=='Continue the same session',replayed
        assert 'Fixture completed.' in replayed[1][1],replayed
        image='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=='
        send(dict(id=13,method='session/prompt',params={'sessionId':session,'prompt':[
            {'type':'text','text':'Look at this and the notes'},
            {'type':'image','mimeType':'image/png','data':image},
            {'type':'resource','resource':{'uri':'file:///notes.md','mimeType':'text/markdown','text':'NOTES-BODY'}}]}))
        while True:
            value=receive()
            if value.get('id')==13:
                assert value['result']['stopReason']=='end_turn',value
                break
        value=rpc(14,'session/prompt',{'sessionId':session,'prompt':[{'type':'audio','mimeType':'audio/wav','data':'AAAA'}]})
        assert 'error' in value,value
    p.stdin.close()
    p.wait(timeout=10)
    print(json.dumps({'ok':True,'mode':mode}))
finally:
    if p.poll() is None:
        p.kill()
        p.wait()
