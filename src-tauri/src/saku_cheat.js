/*:
 * @target MZ MV
 * @plugindesc SakuGame 无界面游戏桥接插件（配合 SakuGame 独立修改器悬浮窗 + 左 Ctrl 加速）v2.0
 * @author SakuGame
 * @param bridgePort
 * @text 桥接端口
 * @default 0
 * @param sessionToken
 * @text 会话令牌
 * @default
 * @param ctrlSpeedup
 * @text 启用左 Ctrl 加速
 * @default true
 * @param speedRate
 * @text 默认加速倍率
 * @default 3
 */

(function () {
  "use strict";
  if (window.__SAKU_CHEAT_BRIDGE_LOADED__) return;
  window.__SAKU_CHEAT_BRIDGE_LOADED__ = true;

  function readPluginParams() {
    var raw = {};
    try {
      if (window.PluginManager && typeof PluginManager.parameters === "function") {
        raw = PluginManager.parameters("SakuCheat") || {};
      }
    } catch (_) {}
    var port = parseInt(raw.bridgePort, 10);
    if (!isFinite(port) || port <= 0) port = 0;
    var rate = parseInt(raw.speedRate, 10);
    if (!isFinite(rate) || rate < 2 || rate > 10) rate = 3;
    return {
      bridgePort: port,
      sessionToken: String(raw.sessionToken || ""),
      ctrlSpeedup: raw.ctrlSpeedup !== "false",
      speedRate: rate,
    };
  }

  var params = readPluginParams();
  var state = {
    ctrlSpeedup: params.ctrlSpeedup,
    speedRate: params.speedRate,
    alwaysSpeed: false,
    godMode: false,
    oneHitKill: false,
    noEncounter: false,
    noClip: false,
    fastMove: false,
    leftCtrlHeld: false,
  };

  var pendingQueryResult = null;
  var pendingToast = null;

  function getActiveSpeed() {
    if (state.alwaysSpeed) return state.speedRate;
    if (state.ctrlSpeedup && state.leftCtrlHeld) return state.speedRate;
    return 1;
  }

  function isGameReady() {
    return !!(window.$gameParty && window.$gameActors && window.$gameSwitches && window.$gameVariables);
  }

  // -------------------------------------------------------------------------
  // Left Ctrl (ControlLeft) Speedup Listener — instant 0ms in-game response
  // -------------------------------------------------------------------------

  window.addEventListener(
    "keydown",
    function (e) {
      if (e.code === "ControlLeft") {
        state.leftCtrlHeld = true;
      }
    },
    true
  );
  window.addEventListener(
    "keyup",
    function (e) {
      if (e.code === "ControlLeft") {
        state.leftCtrlHeld = false;
      }
    },
    true
  );
  window.addEventListener("blur", function () {
    state.leftCtrlHeld = false;
  });

  // -------------------------------------------------------------------------
  // Engine Hooks (MV & MZ compatible, zero DOM added to game window)
  // -------------------------------------------------------------------------

  var hooksInstalled = false;
  function installHooks() {
    if (hooksInstalled) return;
    if (!window.SceneManager || !window.Game_Player || !window.Game_Battler) return;
    hooksInstalled = true;

    if (typeof SceneManager.updateScene === "function") {
      var origUpdateScene = SceneManager.updateScene;
      var inExtraTick = false;
      SceneManager.updateScene = function () {
        origUpdateScene.call(this);
        if (inExtraTick) return;
        var speed = getActiveSpeed();
        if (speed <= 1) return;
        inExtraTick = true;
        try {
          for (var i = 1; i < speed; i++) {
            if (!this._scene || !this._scene.isActive || !this._scene.isActive()) break;
            if (typeof this.isSceneChanging === "function" && this.isSceneChanging()) break;
            origUpdateScene.call(this);
          }
        } finally {
          inExtraTick = false;
        }
      };
    }

    if (Game_Battler.prototype.gainHp) {
      var origGainHp = Game_Battler.prototype.gainHp;
      Game_Battler.prototype.gainHp = function (value) {
        if (state.godMode && this.isActor && this.isActor() && value < 0) {
          value = 0;
        }
        return origGainHp.call(this, value);
      };
    }
    if (Game_Battler.prototype.setHp) {
      var origSetHp = Game_Battler.prototype.setHp;
      Game_Battler.prototype.setHp = function (hp) {
        if (state.godMode && this.isActor && this.isActor() && hp < 1) {
          hp = Math.max(1, this.mhp || 1);
        }
        return origSetHp.call(this, hp);
      };
    }
    if (Game_Battler.prototype.gainMp) {
      var origGainMp = Game_Battler.prototype.gainMp;
      Game_Battler.prototype.gainMp = function (value) {
        if (state.godMode && this.isActor && this.isActor() && value < 0) {
          value = 0;
        }
        return origGainMp.call(this, value);
      };
    }

    if (window.Game_Action && Game_Action.prototype.executeHpDamage) {
      var origExecHp = Game_Action.prototype.executeHpDamage;
      Game_Action.prototype.executeHpDamage = function (target, value) {
        if (
          state.oneHitKill &&
          this.subject &&
          this.subject() &&
          this.subject().isActor &&
          this.subject().isActor() &&
          target &&
          target.isEnemy &&
          target.isEnemy() &&
          value > 0
        ) {
          value = Math.max(value, target.hp || 999999);
        }
        return origExecHp.call(this, target, value);
      };
    }

    if (Game_Player.prototype.executeEncounter) {
      var origEncounter = Game_Player.prototype.executeEncounter;
      Game_Player.prototype.executeEncounter = function () {
        if (state.noEncounter) return false;
        return origEncounter.call(this);
      };
    }

    if (Game_Player.prototype.isDebugThrough) {
      var origThrough = Game_Player.prototype.isDebugThrough;
      Game_Player.prototype.isDebugThrough = function () {
        if (state.noClip) return true;
        return origThrough.call(this);
      };
    }

    if (Game_Player.prototype.realMoveSpeed) {
      var origMoveSpeed = Game_Player.prototype.realMoveSpeed;
      Game_Player.prototype.realMoveSpeed = function () {
        var base = origMoveSpeed.call(this);
        return state.fastMove ? Math.min(6.5, base + 1.5) : base;
      };
    }
  }

  // -------------------------------------------------------------------------
  // Command Execution from SakuGame Standalone Cheat Window
  // -------------------------------------------------------------------------

  function collectSnapshot() {
    var ready = isGameReady();
    var actors = [];
    if (ready) {
      var partyIds = {};
      var members = $gameParty.members();
      for (var m = 0; m < members.length; m++) {
        partyIds[members[m].actorId()] = true;
      }
      var maxId = window.$dataActors ? $dataActors.length : 0;
      for (var i = 1; i < maxId; i++) {
        if (!$dataActors[i] || !$dataActors[i].name) continue;
        var a = $gameActors.actor(i);
        if (!a) continue;
        var pArr = [];
        for (var p = 0; p < 8; p++) pArr.push(a.param(p));
        actors.push({
          id: a.actorId(),
          name: a.name(),
          in_party: !!partyIds[a.actorId()],
          level: a.level,
          max_level: a.maxLevel(),
          hp: a.hp,
          mhp: a.mhp,
          mp: a.mp,
          mmp: a.mmp,
          params: pArr,
        });
      }
    }
    var snap = {
      token: params.sessionToken,
      ready: ready,
      left_ctrl_held: state.leftCtrlHeld,
      active_speed: getActiveSpeed(),
      in_battle: ready ? !!$gameParty.inBattle() : false,
      gold: ready ? $gameParty.gold() : 0,
      actors: actors,
      toggles: {
        ctrlSpeedup: state.ctrlSpeedup,
        speedRate: state.speedRate,
        alwaysSpeed: state.alwaysSpeed,
        godMode: state.godMode,
        oneHitKill: state.oneHitKill,
        noEncounter: state.noEncounter,
        noClip: state.noClip,
        fastMove: state.fastMove,
      },
    };
    if (pendingQueryResult) {
      snap.query_result = pendingQueryResult;
      pendingQueryResult = null;
    }
    if (pendingToast) {
      snap.ack_toast = pendingToast;
      pendingToast = null;
    }
    return snap;
  }

  function runCommand(cmd) {
    if (!cmd || !cmd.type) return;
    try {
      switch (cmd.type) {
        case "setToggle": {
          var k = cmd.key;
          if (k === "speedRate") {
            var r = parseInt(cmd.value, 10);
            if (isFinite(r) && r >= 2 && r <= 10) state.speedRate = r;
          } else if (Object.prototype.hasOwnProperty.call(state, k)) {
            state[k] = !!cmd.value;
          }
          break;
        }
        case "healAll": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          var ms = $gameParty.members();
          for (var i = 0; i < ms.length; i++) ms[i].recoverAll();
          pendingToast = "全队已恢复满状态";
          break;
        }
        case "winBattle": {
          if (!isGameReady() || !$gameParty.inBattle() || !window.BattleManager) {
            pendingToast = "当前不在战斗中";
            break;
          }
          var enemies = $gameTroop.aliveMembers();
          for (var e = 0; e < enemies.length; e++) enemies[e].setHp(0);
          if (typeof BattleManager.checkBattleEnd === "function") BattleManager.checkBattleEnd();
          pendingToast = "已触发战斗胜利";
          break;
        }
        case "forceSave": {
          if (window.SceneManager && window.Scene_Save && isGameReady()) {
            SceneManager.push(Scene_Save);
            pendingToast = "已打开存档界面";
          } else {
            pendingToast = "请先进入游戏存档";
          }
          break;
        }
        case "gotoTitle": {
          if (window.SceneManager && window.Scene_Title) {
            SceneManager.goto(Scene_Title);
            pendingToast = "已返回标题画面";
          }
          break;
        }
        case "setGold": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          var gVal = parseInt(cmd.value, 10);
          if (isFinite(gVal)) {
            $gameParty.gainGold(gVal - $gameParty.gold());
            pendingToast = "金钱已设为 " + $gameParty.gold();
          }
          break;
        }
        case "addGold": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          var gAdd = parseInt(cmd.delta, 10);
          if (isFinite(gAdd)) {
            $gameParty.gainGold(gAdd);
            pendingToast = "当前金钱：" + $gameParty.gold();
          }
          break;
        }
        case "setActorLevel": {
          if (!isGameReady()) break;
          var a = $gameActors.actor(parseInt(cmd.actorId, 10));
          var lv = parseInt(cmd.level, 10);
          if (a && isFinite(lv) && lv >= 1) {
            a.changeLevel(lv, false);
            a.recoverAll();
            pendingToast = a.name() + " 等级已设为 " + a.level;
          }
          break;
        }
        case "maxActorLevel": {
          if (!isGameReady()) break;
          var am = $gameActors.actor(parseInt(cmd.actorId, 10));
          if (am) {
            am.changeLevel(am.maxLevel(), false);
            am.recoverAll();
            pendingToast = am.name() + " 已满级";
          }
          break;
        }
        case "healActor": {
          if (!isGameReady()) break;
          var ah = $gameActors.actor(parseInt(cmd.actorId, 10));
          if (ah) {
            ah.recoverAll();
            pendingToast = ah.name() + " 状态已回满";
          }
          break;
        }
        case "learnAllSkills": {
          if (!isGameReady() || !window.$dataSkills) break;
          var ask = $gameActors.actor(parseInt(cmd.actorId, 10));
          if (ask) {
            var cnt = 0;
            for (var sk = 1; sk < $dataSkills.length; sk++) {
              if ($dataSkills[sk] && $dataSkills[sk].name) {
                ask.learnSkill(sk);
                cnt++;
              }
            }
            pendingToast = ask.name() + " 已习得 " + cnt + " 项技能";
          }
          break;
        }
        case "addActorParam": {
          if (!isGameReady()) break;
          var ap = $gameActors.actor(parseInt(cmd.actorId, 10));
          var pidx = parseInt(cmd.paramIndex, 10);
          var padd = parseInt(cmd.delta, 10);
          if (ap && isFinite(pidx) && isFinite(padd)) {
            ap.addParam(pidx, padd);
            if (pidx === 0 || pidx === 1) ap.recoverAll();
            pendingToast = "属性已 +" + padd;
          }
          break;
        }
        case "queryItems": {
          var sub = cmd.subTab || "items";
          var dbArr =
            sub === "weapons" ? window.$dataWeapons : sub === "armors" ? window.$dataArmors : window.$dataItems;
          var q = String(cmd.query || "").trim().toLowerCase();
          var rows = [];
          var total = 0;
          if (isGameReady() && dbArr) {
            for (var ii = 1; ii < dbArr.length; ii++) {
              var item = dbArr[ii];
              if (!item || !item.name) continue;
              if (q && item.name.toLowerCase().indexOf(q) === -1 && String(item.id).indexOf(q) === -1) continue;
              total++;
              if (rows.length < 120) {
                rows.push({ id: item.id, name: item.name, count: $gameParty.numItems(item) });
              }
            }
          }
          pendingQueryResult = { req_id: cmd.reqId || 0, kind: "items", sub_tab: sub, total: total, rows: rows };
          break;
        }
        case "gainItem": {
          if (!isGameReady()) break;
          var sub2 = cmd.subTab || "items";
          var dbArr2 =
            sub2 === "weapons" ? window.$dataWeapons : sub2 === "armors" ? window.$dataArmors : window.$dataItems;
          var iid = parseInt(cmd.id, 10);
          var delta = parseInt(cmd.delta, 10);
          if (dbArr2 && dbArr2[iid] && isFinite(delta)) {
            $gameParty.gainItem(dbArr2[iid], delta);
          }
          break;
        }
        case "gainAllFilteredItems": {
          if (!isGameReady()) break;
          var sub3 = cmd.subTab || "items";
          var dbArr3 =
            sub3 === "weapons" ? window.$dataWeapons : sub3 === "armors" ? window.$dataArmors : window.$dataItems;
          var q3 = String(cmd.query || "").trim().toLowerCase();
          var delta3 = parseInt(cmd.delta, 10) || 99;
          var added = 0;
          if (dbArr3) {
            for (var iii = 1; iii < dbArr3.length; iii++) {
              var it3 = dbArr3[iii];
              if (!it3 || !it3.name) continue;
              if (q3 && it3.name.toLowerCase().indexOf(q3) === -1 && String(it3.id).indexOf(q3) === -1) continue;
              $gameParty.gainItem(it3, delta3);
              added++;
            }
          }
          pendingToast = "已为 " + added + " 项各增加 " + delta3;
          break;
        }
        case "queryFlags": {
          var fsub = cmd.subTab || "switches";
          var isSw = fsub === "switches";
          var fq = String(cmd.query || "").trim().toLowerCase();
          var nzOnly = !!cmd.nonZeroOnly;
          var frows = [];
          var ftotal = 0;
          if (isGameReady() && window.$dataSystem) {
            var names = isSw ? $dataSystem.switches || [] : $dataSystem.variables || [];
            for (var fi = 1; fi < names.length; fi++) {
              var fname = names[fi] || "";
              var fval = isSw ? $gameSwitches.value(fi) : $gameVariables.value(fi);
              if (nzOnly) {
                if (isSw && !fval) continue;
                if (!isSw && (!fval || fval === 0)) continue;
              }
              if (fq && fname.toLowerCase().indexOf(fq) === -1 && String(fi).indexOf(fq) === -1) continue;
              ftotal++;
              if (frows.length < 120) {
                frows.push({ id: fi, name: fname, value: fval });
              }
            }
          }
          pendingQueryResult = { req_id: cmd.reqId || 0, kind: "flags", sub_tab: fsub, total: ftotal, rows: frows };
          break;
        }
        case "setSwitch": {
          if (!isGameReady()) break;
          var swId = parseInt(cmd.id, 10);
          if (isFinite(swId) && swId >= 1) {
            $gameSwitches.setValue(swId, !!cmd.value);
            pendingToast = "开关 #" + swId + " → " + (cmd.value ? "ON" : "OFF");
          }
          break;
        }
        case "setVariable": {
          if (!isGameReady()) break;
          var varId = parseInt(cmd.id, 10);
          if (isFinite(varId) && varId >= 1) {
            var rawV = String(cmd.value == null ? "" : cmd.value).trim();
            var numV = Number(rawV);
            var finalV = rawV !== "" && isFinite(numV) ? numV : rawV;
            $gameVariables.setValue(varId, finalV);
            pendingToast = "变量 #" + varId + " → " + finalV;
          }
          break;
        }
      }
    } catch (err) {
      pendingToast = "操作失败：" + (err && err.message ? err.message : String(err));
    }
  }

  // -------------------------------------------------------------------------
  // Localhost XHR Poll Bridge to SakuGame Standalone Cheat Window
  // -------------------------------------------------------------------------

  var pollBusy = false;
  function pollOnce() {
    if (!params.bridgePort || pollBusy) return;
    pollBusy = true;
    try {
      var xhr = new XMLHttpRequest();
      xhr.open("POST", "http://127.0.0.1:" + params.bridgePort + "/poll", true);
      xhr.timeout = 1500;
      xhr.setRequestHeader("Content-Type", "application/json");
      xhr.onreadystatechange = function () {
        if (xhr.readyState !== 4) return;
        pollBusy = false;
        if (xhr.status === 200 && xhr.responseText) {
          try {
            var data = JSON.parse(xhr.responseText);
            if (data && Array.isArray(data.commands)) {
              for (var i = 0; i < data.commands.length; i++) {
                runCommand(data.commands[i]);
              }
            }
          } catch (_) {}
        }
      };
      xhr.onerror = function () { pollBusy = false; };
      xhr.ontimeout = function () { pollBusy = false; };
      xhr.send(JSON.stringify(collectSnapshot()));
    } catch (_) {
      pollBusy = false;
    }
  }

  function boot() {
    installHooks();
    if (!hooksInstalled) {
      setTimeout(boot, 200);
      return;
    }
    if (params.bridgePort > 0) {
      setInterval(pollOnce, 250);
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
})();
