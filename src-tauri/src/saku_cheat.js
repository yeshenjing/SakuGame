/*:
 * @target MZ MV
 * @plugindesc SakuGame 无界面游戏桥接插件（MTool 风格独立修改器窗口 + 左 Ctrl 加速）v3.0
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
    var rate = parseFloat(raw.speedRate);
    if (!isFinite(rate) || rate < 1 || rate > 20) rate = 3;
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
    moveSpeedAdd: 0,
    expRate: 1,
    fontSizeOffset: 0,
    noClip: false,
    clickTeleport: false,
    encounterEnabled: true,
    unlockEquip: false,
    unlockChoices: false,
    touchMove: true,
    oneHitKill: false,
    hpLock: false,
    hpLockVal: 9999,
    hpLockMax: true,
    mpLock: false,
    mpLockVal: 9999,
    mpLockMax: true,
    tpLock: false,
    tpLockVal: 100,
    tpLockMax: true,
    leftCtrlHeld: false,
  };

  var locks = {
    gold: null,
    switches: {},
    variables: {},
  };

  var pendingQueryResult = null;
  var pendingToast = null;

  // Live Hot-Reload Runtime Translation Dictionary (MTool-style, zero game restart)
  var transEnabled = true;
  var transDict = {};
  var transTrimDict = {};
  var transCount = 0;
  var transBusy = false;

  function trLine(str) {
    if (!str || typeof str !== "string") return str;
    if (Object.prototype.hasOwnProperty.call(transDict, str)) {
      return transDict[str];
    }
    var trimmed = str.trim();
    if (trimmed && Object.prototype.hasOwnProperty.call(transTrimDict, trimmed)) {
      var idx = str.indexOf(trimmed);
      var lead = idx > 0 ? str.slice(0, idx) : "";
      var tail = str.slice(idx + trimmed.length);
      return lead + transTrimDict[trimmed] + tail;
    }
    return str;
  }

  function trText(text) {
    if (!transEnabled || transCount === 0 || typeof text !== "string" || !text) {
      return text;
    }
    if (Object.prototype.hasOwnProperty.call(transDict, text)) {
      return transDict[text];
    }
    var trimmed = text.trim();
    if (trimmed && Object.prototype.hasOwnProperty.call(transTrimDict, trimmed)) {
      var idx = text.indexOf(trimmed);
      var lead = idx > 0 ? text.slice(0, idx) : "";
      var tail = text.slice(idx + trimmed.length);
      return lead + transTrimDict[trimmed] + tail;
    }
    if (text.indexOf("\n") !== -1) {
      var parts = text.split("\n");
      var changed = false;
      for (var i = 0; i < parts.length; i++) {
        var r = trLine(parts[i]);
        if (r !== parts[i]) {
          parts[i] = r;
          changed = true;
        }
      }
      if (changed) return parts.join("\n");
    }
    return text;
  }

  function refreshLiveUi() {
    try {
      if (window.SceneManager && SceneManager._scene && SceneManager._scene._windowLayer) {
        var list = SceneManager._scene._windowLayer.children || [];
        for (var i = 0; i < list.length; i++) {
          var w = list[i];
          if (w && typeof w.refresh === "function") {
            try { w.refresh(); } catch (_) {}
          }
        }
      }
    } catch (_) {}
  }

  function fetchLiveTranslations(silent) {
    if (!params.bridgePort || transBusy) return;
    transBusy = true;
    try {
      var xhr = new XMLHttpRequest();
      var url =
        "http://127.0.0.1:" +
        params.bridgePort +
        "/translations?token=" +
        encodeURIComponent(params.sessionToken || "");
      xhr.open("GET", url, true);
      xhr.timeout = 8000;
      xhr.onreadystatechange = function () {
        if (xhr.readyState !== 4) return;
        transBusy = false;
        if (xhr.status === 200 && xhr.responseText) {
          try {
            var data = JSON.parse(xhr.responseText);
            if (data && data.ok && data.map && typeof data.map === "object") {
              var nextDict = data.map;
              var nextTrim = {};
              var keys = Object.keys(nextDict);
              for (var i = 0; i < keys.length; i++) {
                var k = keys[i];
                var v = nextDict[k];
                var tk = k.trim();
                if (tk && !Object.prototype.hasOwnProperty.call(nextTrim, tk)) {
                  nextTrim[tk] = typeof v === "string" ? v.trim() : String(v);
                }
              }
              transDict = nextDict;
              transTrimDict = nextTrim;
              transCount = keys.length;
              if (transCount > 0) {
                refreshLiveUi();
              }
              if (!silent) {
                pendingToast =
                  transCount > 0
                    ? "已热载入 " + transCount + " 条实时译文（无需重启游戏）"
                    : "暂无可载入的已翻译文本";
              }
            }
          } catch (_) {}
        }
      };
      xhr.onerror = function () { transBusy = false; };
      xhr.ontimeout = function () { transBusy = false; };
      xhr.send();
    } catch (_) {
      transBusy = false;
    }
  }

  function getActiveSpeed() {
    var r = Math.max(1, Math.min(20, Math.round(state.speedRate || 1)));
    if (state.alwaysSpeed) return r;
    if (state.ctrlSpeedup && state.leftCtrlHeld) return Math.max(2, r);
    return 1;
  }

  function isGameReady() {
    return !!(
      window.$gameParty &&
      window.$gameActors &&
      window.$gameSwitches &&
      window.$gameVariables &&
      window.$gameSystem &&
      window.$gamePlayer
    );
  }

  function currentSceneName() {
    try {
      if (window.SceneManager && SceneManager._scene && SceneManager._scene.constructor) {
        return SceneManager._scene.constructor.name || "";
      }
    } catch (_) {}
    return "";
  }

  function currentMapName() {
    try {
      if (window.$gameMap && window.$dataMapInfos) {
        var mid = $gameMap.mapId();
        var info = $dataMapInfos[mid];
        if (info && info.name) return String(info.name);
      }
    } catch (_) {}
    return "";
  }

  function targetLockValue(actor, kind) {
    if (kind === "hp") {
      return state.hpLockMax ? Math.max(1, actor.mhp || 1) : Math.max(0, Math.min(actor.mhp || 999999, state.hpLockVal));
    }
    if (kind === "mp") {
      return state.mpLockMax ? Math.max(0, actor.mmp || 0) : Math.max(0, Math.min(actor.mmp || 999999, state.mpLockVal));
    }
    var maxTp = typeof actor.maxTp === "function" ? actor.maxTp() : 100;
    return state.tpLockMax ? maxTp : Math.max(0, Math.min(maxTp, state.tpLockVal));
  }

  function applyContinuousLocks() {
    if (!isGameReady()) return;
    try {
      if (locks.gold !== null && isFinite(locks.gold)) {
        var curGold = $gameParty.gold();
        if (curGold !== locks.gold) {
          $gameParty.gainGold(locks.gold - curGold);
        }
      }
      var swKeys = Object.keys(locks.switches);
      for (var i = 0; i < swKeys.length; i++) {
        var swId = parseInt(swKeys[i], 10);
        var swWant = !!locks.switches[swKeys[i]];
        if (isFinite(swId) && $gameSwitches.value(swId) !== swWant) {
          $gameSwitches.setValue(swId, swWant);
        }
      }
      var varKeys = Object.keys(locks.variables);
      for (var j = 0; j < varKeys.length; j++) {
        var varId = parseInt(varKeys[j], 10);
        var varWant = locks.variables[varKeys[j]];
        if (isFinite(varId) && $gameVariables.value(varId) !== varWant) {
          $gameVariables.setValue(varId, varWant);
        }
      }
      if (state.hpLock || state.mpLock || state.tpLock) {
        var members = $gameParty.members();
        for (var m = 0; m < members.length; m++) {
          var actor = members[m];
          if (!actor) continue;
          if (state.hpLock) {
            var wantHp = targetLockValue(actor, "hp");
            if (actor.hp !== wantHp) actor._hp = wantHp;
          }
          if (state.mpLock) {
            var wantMp = targetLockValue(actor, "mp");
            if (actor.mp !== wantMp) actor._mp = wantMp;
          }
          if (state.tpLock) {
            var wantTp = targetLockValue(actor, "tp");
            if (actor.tp !== wantTp) actor._tp = wantTp;
          }
        }
      }
    } catch (_) {}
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
  var lockFrameTick = 0;
  function installHooks() {
    if (hooksInstalled) return;
    if (!window.SceneManager || !window.Game_Player || !window.Game_Battler) return;
    hooksInstalled = true;

    // 1. Speedup + periodic continuous locks
    if (typeof SceneManager.updateScene === "function") {
      var origUpdateScene = SceneManager.updateScene;
      var inExtraTick = false;
      SceneManager.updateScene = function () {
        origUpdateScene.call(this);
        if (inExtraTick) return;
        lockFrameTick++;
        if (lockFrameTick >= 10) {
          lockFrameTick = 0;
          applyContinuousLocks();
        }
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

    // 2. God Mode HP / MP / TP Locks
    if (Game_Battler.prototype.gainHp) {
      var origGainHp = Game_Battler.prototype.gainHp;
      Game_Battler.prototype.gainHp = function (value) {
        if (state.hpLock && this.isActor && this.isActor()) {
          this._hp = targetLockValue(this, "hp");
          return;
        }
        return origGainHp.call(this, value);
      };
    }
    if (Game_Battler.prototype.setHp) {
      var origSetHp = Game_Battler.prototype.setHp;
      Game_Battler.prototype.setHp = function (hp) {
        if (state.hpLock && this.isActor && this.isActor()) {
          hp = targetLockValue(this, "hp");
        }
        return origSetHp.call(this, hp);
      };
    }
    if (Game_Battler.prototype.gainMp) {
      var origGainMp = Game_Battler.prototype.gainMp;
      Game_Battler.prototype.gainMp = function (value) {
        if (state.mpLock && this.isActor && this.isActor()) {
          this._mp = targetLockValue(this, "mp");
          return;
        }
        return origGainMp.call(this, value);
      };
    }
    if (Game_Battler.prototype.setMp) {
      var origSetMp = Game_Battler.prototype.setMp;
      Game_Battler.prototype.setMp = function (mp) {
        if (state.mpLock && this.isActor && this.isActor()) {
          mp = targetLockValue(this, "mp");
        }
        return origSetMp.call(this, mp);
      };
    }
    if (Game_Battler.prototype.gainTp) {
      var origGainTp = Game_Battler.prototype.gainTp;
      Game_Battler.prototype.gainTp = function (value) {
        if (state.tpLock && this.isActor && this.isActor()) {
          this._tp = targetLockValue(this, "tp");
          return;
        }
        return origGainTp.call(this, value);
      };
    }
    if (Game_Battler.prototype.setTp) {
      var origSetTp = Game_Battler.prototype.setTp;
      Game_Battler.prototype.setTp = function (tp) {
        if (state.tpLock && this.isActor && this.isActor()) {
          tp = targetLockValue(this, "tp");
        }
        return origSetTp.call(this, tp);
      };
    }

    // 3. One-Hit Kill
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

    // 4. Encounter Toggle
    if (Game_Player.prototype.executeEncounter) {
      var origEncounter = Game_Player.prototype.executeEncounter;
      Game_Player.prototype.executeEncounter = function () {
        if (!state.encounterEnabled) return false;
        return origEncounter.call(this);
      };
    }

    // 5. No-Clip (Through)
    if (Game_Player.prototype.isDebugThrough) {
      var origThrough = Game_Player.prototype.isDebugThrough;
      Game_Player.prototype.isDebugThrough = function () {
        if (state.noClip) return true;
        return origThrough.call(this);
      };
    }

    // 6. Move Speed Bonus
    if (Game_Player.prototype.realMoveSpeed) {
      var origMoveSpeed = Game_Player.prototype.realMoveSpeed;
      Game_Player.prototype.realMoveSpeed = function () {
        var base = origMoveSpeed.call(this);
        var bonus = Number(state.moveSpeedAdd) || 0;
        if (bonus === 0) return base;
        return Math.max(1, Math.min(8, base + bonus));
      };
    }

    // 7. Click Teleport & Touch Move Toggle
    if (window.Scene_Map && Scene_Map.prototype.processMapTouch) {
      var origProcessMapTouch = Scene_Map.prototype.processMapTouch;
      Scene_Map.prototype.processMapTouch = function () {
        if (state.clickTeleport && window.TouchInput && TouchInput.isTriggered()) {
          if (window.$gameMap && window.$gamePlayer) {
            var tx = $gameMap.canvasToMapX(TouchInput.x);
            var ty = $gameMap.canvasToMapY(TouchInput.y);
            if ($gameMap.isValid(tx, ty)) {
              $gamePlayer.locate(tx, ty);
              if (window.$gameTemp && $gameTemp.clearDestination) {
                $gameTemp.clearDestination();
              }
              return;
            }
          }
        }
        if (!state.touchMove) {
          return;
        }
        return origProcessMapTouch.call(this);
      };
    }

    // 8. Unlock Equip Slots
    if (window.Game_BattlerBase) {
      if (Game_BattlerBase.prototype.isEquipTypeLocked) {
        var origEqLocked = Game_BattlerBase.prototype.isEquipTypeLocked;
        Game_BattlerBase.prototype.isEquipTypeLocked = function (etypeId) {
          if (state.unlockEquip) return false;
          return origEqLocked.call(this, etypeId);
        };
      }
      if (Game_BattlerBase.prototype.isEquipTypeSealed) {
        var origEqSealed = Game_BattlerBase.prototype.isEquipTypeSealed;
        Game_BattlerBase.prototype.isEquipTypeSealed = function (etypeId) {
          if (state.unlockEquip) return false;
          return origEqSealed.call(this, etypeId);
        };
      }
    }

    // 9. Unlock Choices
    if (window.Window_ChoiceList && Window_ChoiceList.prototype.isCommandEnabled) {
      var origChoiceEnabled = Window_ChoiceList.prototype.isCommandEnabled;
      Window_ChoiceList.prototype.isCommandEnabled = function (index) {
        if (state.unlockChoices) return true;
        return origChoiceEnabled.call(this, index);
      };
    }

    // 10. EXP Multiplier
    if (window.Game_Actor && Game_Actor.prototype.finalExpRate) {
      var origFinalExpRate = Game_Actor.prototype.finalExpRate;
      Game_Actor.prototype.finalExpRate = function () {
        var rate = Number(state.expRate);
        if (!isFinite(rate) || rate < 0) rate = 1;
        return origFinalExpRate.call(this) * rate;
      };
    }

    // 11. Font Size Adjustment (MV & MZ)
    if (window.Game_System && Game_System.prototype.mainFontSize) {
      var origMainFontSize = Game_System.prototype.mainFontSize;
      Game_System.prototype.mainFontSize = function () {
        var base = origMainFontSize.call(this);
        var off = parseInt(state.fontSizeOffset, 10) || 0;
        return Math.max(10, Math.min(48, base + off));
      };
    }
    if (window.Window_Base && Window_Base.prototype.standardFontSize) {
      var origStdFontSize = Window_Base.prototype.standardFontSize;
      Window_Base.prototype.standardFontSize = function () {
        var base = origStdFontSize.call(this);
        var off = parseInt(state.fontSizeOffset, 10) || 0;
        return Math.max(10, Math.min(48, base + off));
      };
    }

    // 12. Live Runtime Translation Hooks (MV & MZ, zero restart, toggleable live)
    if (window.Game_Message) {
      if (Game_Message.prototype.add) {
        var origMsgAdd = Game_Message.prototype.add;
        Game_Message.prototype.add = function (text) {
          return origMsgAdd.call(this, trText(text));
        };
      }
      if (Game_Message.prototype.setSpeakerName) {
        var origSpeaker = Game_Message.prototype.setSpeakerName;
        Game_Message.prototype.setSpeakerName = function (speakerName) {
          return origSpeaker.call(this, trText(speakerName));
        };
      }
      if (Game_Message.prototype.setChoices) {
        var origChoices = Game_Message.prototype.setChoices;
        Game_Message.prototype.setChoices = function (choices, defaultType, cancelType) {
          if (transEnabled && transCount > 0 && Array.isArray(choices)) {
            var mapped = [];
            for (var ci = 0; ci < choices.length; ci++) {
              mapped.push(trText(choices[ci]));
            }
            choices = mapped;
          }
          return origChoices.call(this, choices, defaultType, cancelType);
        };
      }
    }

    if (window.Window_Base) {
      if (Window_Base.prototype.drawText) {
        var origWinDrawText = Window_Base.prototype.drawText;
        Window_Base.prototype.drawText = function (text, x, y, maxWidth, align) {
          if (typeof text === "string") text = trText(text);
          return origWinDrawText.call(this, text, x, y, maxWidth, align);
        };
      }
      if (Window_Base.prototype.drawTextEx) {
        var origWinDrawTextEx = Window_Base.prototype.drawTextEx;
        Window_Base.prototype.drawTextEx = function (text, x, y, width) {
          if (typeof text === "string") text = trText(text);
          return origWinDrawTextEx.call(this, text, x, y, width);
        };
      }
      if (Window_Base.prototype.textWidth) {
        var origWinTextWidth = Window_Base.prototype.textWidth;
        Window_Base.prototype.textWidth = function (text) {
          if (typeof text === "string") text = trText(text);
          return origWinTextWidth.call(this, text);
        };
      }
    }

    if (window.Window_Help && Window_Help.prototype.setText) {
      var origHelpSetText = Window_Help.prototype.setText;
      Window_Help.prototype.setText = function (text) {
        if (typeof text === "string") text = trText(text);
        return origHelpSetText.call(this, text);
      };
    }

    if (window.Window_BattleLog && Window_BattleLog.prototype.addText) {
      var origBattleLogAdd = Window_BattleLog.prototype.addText;
      Window_BattleLog.prototype.addText = function (text) {
        if (typeof text === "string") text = trText(text);
        return origBattleLogAdd.call(this, text);
      };
    }

    if (window.Bitmap && Bitmap.prototype.drawText) {
      var origBmpDrawText = Bitmap.prototype.drawText;
      Bitmap.prototype.drawText = function (text, x, y, maxWidth, lineHeight, align) {
        if (typeof text === "string") text = trText(text);
        return origBmpDrawText.call(this, text, x, y, maxWidth, lineHeight, align);
      };
    }
  }

  // -------------------------------------------------------------------------
  // Snapshot Collection
  // -------------------------------------------------------------------------

  function buildLocksSummary() {
    var swList = [];
    var swNames = window.$dataSystem && $dataSystem.switches ? $dataSystem.switches : [];
    var swKeys = Object.keys(locks.switches);
    for (var i = 0; i < swKeys.length; i++) {
      var id = parseInt(swKeys[i], 10);
      swList.push({ id: id, name: swNames[id] || "", value: !!locks.switches[swKeys[i]] });
    }
    var varList = [];
    var varNames = window.$dataSystem && $dataSystem.variables ? $dataSystem.variables : [];
    var varKeys = Object.keys(locks.variables);
    for (var j = 0; j < varKeys.length; j++) {
      var vid = parseInt(varKeys[j], 10);
      varList.push({ id: vid, name: varNames[vid] || "", value: locks.variables[varKeys[j]] });
    }
    return {
      gold: locks.gold,
      switches: swList,
      variables: varList,
    };
  }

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
        var clsName = "";
        try {
          if (a.currentClass && a.currentClass()) clsName = a.currentClass().name || "";
        } catch (_) {}
        actors.push({
          id: a.actorId(),
          name: a.name(),
          class_name: clsName,
          in_party: !!partyIds[a.actorId()],
          level: a.level,
          max_level: a.maxLevel(),
          exp: typeof a.currentExp === "function" ? a.currentExp() : 0,
          hp: a.hp,
          mhp: a.mhp,
          mp: a.mp,
          mmp: a.mmp,
          tp: a.tp || 0,
          params: pArr,
        });
      }
    }

    var menuEnabled = ready ? !!$gameSystem.isMenuEnabled() : true;
    var saveEnabled = ready ? !!$gameSystem.isSaveEnabled() : true;
    var formationEnabled = ready ? !!$gameSystem.isFormationEnabled() : true;
    var showFollowers = ready && $gamePlayer.followers ? !!$gamePlayer.followers().isVisible() : true;
    var alwaysDash = window.ConfigManager ? !!ConfigManager.alwaysDash : false;

    var snap = {
      token: params.sessionToken,
      ready: ready,
      left_ctrl_held: state.leftCtrlHeld,
      active_speed: getActiveSpeed(),
      in_battle: ready ? !!$gameParty.inBattle() : false,
      gold: ready ? $gameParty.gold() : 0,
      map_id: ready && window.$gameMap ? $gameMap.mapId() : 0,
      map_name: ready ? currentMapName() : "",
      player_x: ready ? $gamePlayer.x : 0,
      player_y: ready ? $gamePlayer.y : 0,
      scene_name: currentSceneName(),
      actors: actors,
      locks: buildLocksSummary(),
      trans_enabled: transEnabled,
      trans_count: transCount,
      toggles: {
        ctrlSpeedup: state.ctrlSpeedup,
        speedRate: state.speedRate,
        alwaysSpeed: state.alwaysSpeed,
        moveSpeedAdd: state.moveSpeedAdd,
        expRate: state.expRate,
        fontSizeOffset: state.fontSizeOffset,
        godMode: state.hpLock,
        oneHitKill: state.oneHitKill,
        noEncounter: !state.encounterEnabled,
        encounterEnabled: state.encounterEnabled,
        noClip: state.noClip,
        fastMove: state.moveSpeedAdd > 0,
        clickTeleport: state.clickTeleport,
        menuEnabled: menuEnabled,
        saveEnabled: saveEnabled,
        formationEnabled: formationEnabled,
        showFollowers: showFollowers,
        alwaysDash: alwaysDash,
        unlockEquip: state.unlockEquip,
        unlockChoices: state.unlockChoices,
        touchMove: state.touchMove,
        hpLock: state.hpLock,
        hpLockVal: state.hpLockVal,
        hpLockMax: state.hpLockMax,
        mpLock: state.mpLock,
        mpLockVal: state.mpLockVal,
        mpLockMax: state.mpLockMax,
        tpLock: state.tpLock,
        tpLockVal: state.tpLockVal,
        tpLockMax: state.tpLockMax,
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

  // -------------------------------------------------------------------------
  // Command Execution from SakuGame MTool-Style Standalone Window
  // -------------------------------------------------------------------------

  function runCommand(cmd) {
    if (!cmd || !cmd.type) return;
    try {
      switch (cmd.type) {
        case "setToggle": {
          var k = cmd.key;
          var v = cmd.value;
          if (k === "speedRate") {
            var r = parseFloat(v);
            if (isFinite(r) && r >= 1 && r <= 20) state.speedRate = Math.round(r);
          } else if (k === "moveSpeedAdd") {
            var ms = parseFloat(v);
            if (isFinite(ms) && ms >= -3 && ms <= 5) state.moveSpeedAdd = ms;
          } else if (k === "expRate") {
            var er = parseFloat(v);
            if (isFinite(er) && er >= 0 && er <= 1000) state.expRate = er;
          } else if (k === "fontSizeOffset") {
            var fo = parseInt(v, 10);
            if (isFinite(fo) && fo >= -12 && fo <= 16) state.fontSizeOffset = fo;
          } else if (k === "hpLockVal" || k === "mpLockVal" || k === "tpLockVal") {
            var lvNum = parseInt(v, 10);
            if (isFinite(lvNum) && lvNum >= 0) state[k] = lvNum;
          } else if (k === "godMode") {
            state.hpLock = !!v;
            state.mpLock = !!v;
          } else if (k === "noEncounter") {
            state.encounterEnabled = !v;
          } else if (k === "fastMove") {
            state.moveSpeedAdd = v ? 1.5 : 0;
          } else if (k === "menuEnabled") {
            if (isGameReady()) {
              if (v) $gameSystem.enableMenu();
              else $gameSystem.disableMenu();
            }
          } else if (k === "saveEnabled") {
            if (isGameReady()) {
              if (v) $gameSystem.enableSave();
              else $gameSystem.disableSave();
            }
          } else if (k === "formationEnabled") {
            if (isGameReady()) {
              if (v) $gameSystem.enableFormation();
              else $gameSystem.disableFormation();
            }
          } else if (k === "showFollowers") {
            if (isGameReady() && $gamePlayer.followers) {
              if (v) $gamePlayer.followers().show();
              else $gamePlayer.followers().hide();
            }
          } else if (k === "alwaysDash") {
            if (window.ConfigManager) {
              ConfigManager.alwaysDash = !!v;
            }
          } else if (k === "transEnabled") {
            transEnabled = !!v;
            refreshLiveUi();
            pendingToast = transEnabled ? "已开启游戏内实时翻译" : "已暂停游戏内实时翻译（切回原文）";
          } else if (Object.prototype.hasOwnProperty.call(state, k)) {
            state[k] = !!v;
          }
          applyContinuousLocks();
          break;
        }

        // --- SceneManager.push ---
        case "pushScene": {
          if (!window.SceneManager) break;
          var sc = String(cmd.scene || "");
          if (sc === "Pop") {
            SceneManager.pop();
            pendingToast = "已弹出当前场景";
            break;
          }
          var ctor = window["Scene_" + sc];
          if (typeof ctor === "function") {
            if (sc !== "Title" && sc !== "Options" && !isGameReady()) {
              pendingToast = "请先进入游戏存档";
              break;
            }
            SceneManager.push(ctor);
            pendingToast = "已打开 Scene_" + sc;
          } else {
            pendingToast = "当前游戏不包含 Scene_" + sc;
          }
          break;
        }

        // --- Error / Softlock Recovery ---
        case "clearPictures": {
          if (window.$gameScreen && $gameScreen.clearPictures) {
            $gameScreen.clearPictures();
            pendingToast = "已清除屏幕所有图片";
          }
          break;
        }
        case "clearCurrentEvent": {
          if (window.$gameMap && $gameMap._interpreter) {
            $gameMap._interpreter.clear();
          }
          if (window.$gameMessage && $gameMessage.clear) {
            $gameMessage.clear();
          }
          pendingToast = "已清除当前卡住的事件";
          break;
        }
        case "clearMoveRoute": {
          if (window.$gamePlayer) {
            $gamePlayer._moveRouteForcing = false;
            $gamePlayer._moveRoute = null;
          }
          if (window.$gameMap && typeof $gameMap.events === "function") {
            var evs = $gameMap.events();
            for (var ei = 0; ei < evs.length; ei++) {
              if (evs[ei]) {
                evs[ei]._moveRouteForcing = false;
              }
            }
          }
          pendingToast = "已清除强制移动路径";
          break;
        }
        case "closeAllWindows": {
          if (window.$gameMessage && $gameMessage.clear) {
            $gameMessage.clear();
          }
          if (window.SceneManager && SceneManager._scene && SceneManager._scene._windowLayer) {
            var ch = SceneManager._scene._windowLayer.children || [];
            for (var wi = 0; wi < ch.length; wi++) {
              if (ch[wi] && typeof ch[wi].close === "function") {
                try { ch[wi].close(); } catch (_) {}
              }
            }
          }
          pendingToast = "已关闭当前界面窗口";
          break;
        }
        case "gotoTitle": {
          if (window.SceneManager && window.Scene_Title) {
            SceneManager.goto(Scene_Title);
            pendingToast = "已返回标题画面";
          }
          break;
        }
        case "gotoMap": {
          if (window.SceneManager && window.Scene_Map && isGameReady()) {
            SceneManager.goto(Scene_Map);
            pendingToast = "已切回地图场景";
          } else {
            pendingToast = "请先进入游戏存档";
          }
          break;
        }
        case "fadeInScreen": {
          if (window.$gameScreen) {
            if (typeof $gameScreen.startFadeIn === "function") $gameScreen.startFadeIn(1);
            $gameScreen._brightness = 255;
          }
          if (window.SceneManager && SceneManager._scene && typeof SceneManager._scene.startFadeIn === "function") {
            try { SceneManager._scene.startFadeIn(1, false); } catch (_) {}
          }
          pendingToast = "已强制淡入恢复画面";
          break;
        }
        case "fixErrorFreeze": {
          try {
            if (window.Graphics) {
              Graphics._errorShowed = false;
              if (Graphics._errorPrinter) Graphics._errorPrinter.innerHTML = "";
              if (Graphics._canvas) Graphics._canvas.style.opacity = "1";
              if (Graphics._canvas) Graphics._canvas.style.filter = "";
            }
            if (window.$gameMessage && $gameMessage.clear) $gameMessage.clear();
            if (window.$gameMap && $gameMap._interpreter) $gameMap._interpreter.clear();
            if (window.$gamePlayer) {
              $gamePlayer._moveRouteForcing = false;
              $gamePlayer._moveRoute = null;
            }
            if (window.SceneManager) {
              SceneManager._stopped = false;
              if (typeof SceneManager.resume === "function") SceneManager.resume();
              else if (typeof SceneManager.requestUpdate === "function") SceneManager.requestUpdate();
            }
            pendingToast = "已执行报错/卡死恢复";
          } catch (ferr) {
            pendingToast = "恢复异常：" + (ferr && ferr.message ? ferr.message : String(ferr));
          }
          break;
        }

        // --- Battle Controls ---
        case "healAll": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          var msAll = $gameParty.members();
          for (var hi = 0; hi < msAll.length; hi++) msAll[hi].recoverAll();
          pendingToast = "全队已恢复满状态";
          break;
        }
        case "winBattle": {
          if (!isGameReady() || !$gameParty.inBattle() || !window.BattleManager) {
            pendingToast = "当前不在战斗中";
            break;
          }
          var enemiesW = $gameTroop.aliveMembers();
          for (var ew = 0; ew < enemiesW.length; ew++) enemiesW[ew].setHp(0);
          if (typeof BattleManager.checkBattleEnd === "function") BattleManager.checkBattleEnd();
          pendingToast = "已触发战斗胜利";
          break;
        }
        case "escapeBattle": {
          if (!isGameReady() || !$gameParty.inBattle() || !window.BattleManager) {
            pendingToast = "当前不在战斗中";
            break;
          }
          if (typeof BattleManager.processAbort === "function") {
            BattleManager.processAbort();
          } else if (window.SceneManager) {
            SceneManager.pop();
          }
          pendingToast = "已强制逃跑退出战斗";
          break;
        }
        case "enemiesHp1": {
          if (!isGameReady() || !$gameParty.inBattle()) { pendingToast = "当前不在战斗中"; break; }
          var en1 = $gameTroop.aliveMembers();
          for (var e1 = 0; e1 < en1.length; e1++) en1[e1].setHp(1);
          pendingToast = "全部敌人 HP 已设为 1";
          break;
        }
        case "enemiesHpMax": {
          if (!isGameReady() || !$gameParty.inBattle()) { pendingToast = "当前不在战斗中"; break; }
          var enM = $gameTroop.members();
          for (var eM = 0; eM < enM.length; eM++) enM[eM].setHp(enM[eM].mhp);
          pendingToast = "全部敌人 HP 已回满";
          break;
        }
        case "partyHp1": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          state.hpLock = false;
          var p1 = $gameParty.members();
          for (var pi1 = 0; pi1 < p1.length; pi1++) p1[pi1].setHp(1);
          pendingToast = "全队 HP 已设为 1";
          break;
        }
        case "partyHp0": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          state.hpLock = false;
          var p0 = $gameParty.members();
          for (var pi0 = 0; pi0 < p0.length; pi0++) p0[pi0].setHp(0);
          pendingToast = "全队 HP 已清零";
          break;
        }
        case "loseBattle": {
          if (!isGameReady() || !$gameParty.inBattle() || !window.BattleManager) {
            pendingToast = "当前不在战斗中";
            break;
          }
          state.hpLock = false;
          var pl = $gameParty.members();
          for (var pil = 0; pil < pl.length; pil++) pl[pil].setHp(0);
          if (typeof BattleManager.checkBattleEnd === "function") BattleManager.checkBattleEnd();
          pendingToast = "已触发战斗失败";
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

        // --- Gold & Locks ---
        case "setGold": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          var gVal = parseInt(cmd.value, 10);
          if (isFinite(gVal)) {
            $gameParty.gainGold(gVal - $gameParty.gold());
            if (locks.gold !== null) locks.gold = $gameParty.gold();
            pendingToast = "金钱已设为 " + $gameParty.gold();
          }
          break;
        }
        case "addGold": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          var gAdd = parseInt(cmd.delta, 10);
          if (isFinite(gAdd)) {
            $gameParty.gainGold(gAdd);
            if (locks.gold !== null) locks.gold = $gameParty.gold();
            pendingToast = "当前金钱：" + $gameParty.gold();
          }
          break;
        }
        case "setLock": {
          var lkind = cmd.kind;
          if (lkind === "gold") {
            if (cmd.enabled) {
              var gv = parseInt(cmd.value, 10);
              locks.gold = isFinite(gv) ? gv : (isGameReady() ? $gameParty.gold() : 0);
              pendingToast = "已锁定金钱为 " + locks.gold;
            } else {
              locks.gold = null;
              pendingToast = "已解除金钱锁定";
            }
          } else if (lkind === "switch") {
            var lsid = parseInt(cmd.id, 10);
            if (isFinite(lsid) && lsid >= 1) {
              if (cmd.enabled) {
                var sv = cmd.value !== undefined ? !!cmd.value : (isGameReady() ? !!$gameSwitches.value(lsid) : false);
                locks.switches[String(lsid)] = sv;
                pendingToast = "已锁定开关 #" + lsid + " = " + (sv ? "ON" : "OFF");
              } else {
                delete locks.switches[String(lsid)];
                pendingToast = "已解锁开关 #" + lsid;
              }
            }
          } else if (lkind === "variable") {
            var lvid = parseInt(cmd.id, 10);
            if (isFinite(lvid) && lvid >= 1) {
              if (cmd.enabled) {
                var vv = cmd.value !== undefined ? cmd.value : (isGameReady() ? $gameVariables.value(lvid) : 0);
                var nvv = Number(vv);
                locks.variables[String(lvid)] = vv !== "" && isFinite(nvv) ? nvv : vv;
                pendingToast = "已锁定变量 #" + lvid + " = " + locks.variables[String(lvid)];
              } else {
                delete locks.variables[String(lvid)];
                pendingToast = "已解锁变量 #" + lvid;
              }
            }
          }
          applyContinuousLocks();
          break;
        }
        case "clearAllLocks": {
          locks.gold = null;
          locks.switches = {};
          locks.variables = {};
          state.hpLock = false;
          state.mpLock = false;
          state.tpLock = false;
          pendingToast = "已清除全部数据锁定";
          break;
        }

        // --- Actor Operations ---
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
        case "setActorExp": {
          if (!isGameReady()) break;
          var ae = $gameActors.actor(parseInt(cmd.actorId, 10));
          var expVal = parseInt(cmd.exp, 10);
          if (ae && isFinite(expVal) && expVal >= 0 && typeof ae.changeExp === "function") {
            ae.changeExp(expVal, false);
            pendingToast = ae.name() + " 经验已设为 " + expVal;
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
        case "clearActorStates": {
          if (!isGameReady()) break;
          var acs = $gameActors.actor(parseInt(cmd.actorId, 10));
          if (acs && typeof acs.clearStates === "function") {
            acs.clearStates();
            pendingToast = acs.name() + " 异常状态已清空";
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
            pendingToast = ap.name() + " 属性已变更 " + (padd >= 0 ? "+" + padd : padd);
          }
          break;
        }
        case "setActorParam": {
          if (!isGameReady()) break;
          var ap2 = $gameActors.actor(parseInt(cmd.actorId, 10));
          var pidx2 = parseInt(cmd.paramIndex, 10);
          var target2 = parseInt(cmd.value, 10);
          if (ap2 && isFinite(pidx2) && isFinite(target2)) {
            var cur2 = ap2.param(pidx2);
            var rate2 = 1;
            try {
              if (typeof ap2.paramRate === "function") rate2 *= ap2.paramRate(pidx2) || 1;
              if (typeof ap2.paramBuffRate === "function") rate2 *= ap2.paramBuffRate(pidx2) || 1;
            } catch (_) {}
            var delta2 = rate2 > 0 ? Math.round((target2 - cur2) / rate2) : (target2 - cur2);
            ap2.addParam(pidx2, delta2);
            if (pidx2 === 0 || pidx2 === 1) ap2.recoverAll();
            pendingToast = ap2.name() + " 属性已设为 " + ap2.param(pidx2);
          }
          break;
        }
        case "togglePartyMember": {
          if (!isGameReady()) break;
          var pmId = parseInt(cmd.actorId, 10);
          if (isFinite(pmId) && pmId >= 1) {
            if (cmd.inParty) {
              $gameParty.addActor(pmId);
              pendingToast = "角色 #" + pmId + " 已加入队伍";
            } else {
              $gameParty.removeActor(pmId);
              pendingToast = "角色 #" + pmId + " 已移出队伍";
            }
          }
          break;
        }

        // --- Items / Armors / Weapons ---
        case "queryItems": {
          var sub = cmd.subTab || "items";
          var dbArr =
            sub === "weapons" ? window.$dataWeapons : sub === "armors" ? window.$dataArmors : window.$dataItems;
          var q = String(cmd.query || "").trim().toLowerCase();
          var ownedOnly = !!cmd.ownedOnly;
          var rows = [];
          var total = 0;
          if (isGameReady() && dbArr) {
            for (var ii = 1; ii < dbArr.length; ii++) {
              var item = dbArr[ii];
              if (!item || !item.name) continue;
              var cntNum = $gameParty.numItems(item);
              if (ownedOnly && cntNum <= 0) continue;
              if (
                q &&
                item.name.toLowerCase().indexOf(q) === -1 &&
                String(item.id).indexOf(q) === -1 &&
                String(item.description || "").toLowerCase().indexOf(q) === -1
              ) {
                continue;
              }
              total++;
              if (rows.length < 300) {
                rows.push({
                  id: item.id,
                  name: item.name,
                  count: cntNum,
                  price: item.price || 0,
                  desc: String(item.description || "").replace(/\r?\n/g, " "),
                });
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
        case "setItemCount": {
          if (!isGameReady()) break;
          var subS = cmd.subTab || "items";
          var dbArrS =
            subS === "weapons" ? window.$dataWeapons : subS === "armors" ? window.$dataArmors : window.$dataItems;
          var iidS = parseInt(cmd.id, 10);
          var wantS = parseInt(cmd.count, 10);
          if (dbArrS && dbArrS[iidS] && isFinite(wantS) && wantS >= 0) {
            var curS = $gameParty.numItems(dbArrS[iidS]);
            $gameParty.gainItem(dbArrS[iidS], wantS - curS);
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

        // --- Switches & Variables ---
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
              if (frows.length < 300) {
                var isLocked = isSw
                  ? Object.prototype.hasOwnProperty.call(locks.switches, String(fi))
                  : Object.prototype.hasOwnProperty.call(locks.variables, String(fi));
                frows.push({ id: fi, name: fname, value: fval, locked: isLocked });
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
            if (Object.prototype.hasOwnProperty.call(locks.switches, String(swId))) {
              locks.switches[String(swId)] = !!cmd.value;
            }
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
            if (Object.prototype.hasOwnProperty.call(locks.variables, String(varId))) {
              locks.variables[String(varId)] = finalV;
            }
            pendingToast = "变量 #" + varId + " → " + finalV;
          }
          break;
        }

        // --- Maps, Minimap (地图Ex) & Teleport ---
        case "queryMinimap": {
          if (!isGameReady() || !window.$gameMap) {
            pendingQueryResult = {
              req_id: cmd.reqId || 0,
              kind: "minimap",
              sub_tab: "minimap",
              total: 0,
              rows: [],
            };
            break;
          }
          var mw = $gameMap.width() || 0;
          var mh = $gameMap.height() || 0;
          var mid = $gameMap.mapId() || 0;
          var gridChars = [];
          if (mw > 0 && mh > 0 && mw * mh <= 62500) {
            for (var gy = 0; gy < mh; gy++) {
              for (var gx = 0; gx < mw; gx++) {
                var mask = 0;
                if ($gameMap.isPassable(gx, gy, 2)) mask |= 1;
                if ($gameMap.isPassable(gx, gy, 4)) mask |= 2;
                if ($gameMap.isPassable(gx, gy, 6)) mask |= 4;
                if ($gameMap.isPassable(gx, gy, 8)) mask |= 8;
                gridChars.push(mask.toString(16));
              }
            }
          }
          var evList = [];
          if (typeof $gameMap.events === "function") {
            var rawEvs = $gameMap.events();
            for (var ei2 = 0; ei2 < rawEvs.length && evList.length < 500; ei2++) {
              var ev2 = rawEvs[ei2];
              if (!ev2) continue;
              var eid2 = ev2.eventId();
              var ed2 = typeof ev2.event === "function" ? ev2.event() : null;
              var page2 = typeof ev2.page === "function" ? ev2.page() : null;
              var hasTransfer = false;
              var scanPages = page2 ? [page2] : (ed2 && Array.isArray(ed2.pages) ? ed2.pages : []);
              for (var spi = 0; spi < scanPages.length && !hasTransfer; spi++) {
                var sp = scanPages[spi];
                if (sp && Array.isArray(sp.list)) {
                  for (var li = 0; li < sp.list.length; li++) {
                    if (sp.list[li] && sp.list[li].code === 201) {
                      hasTransfer = true;
                      break;
                    }
                  }
                }
              }
              var ssw = { A: false, B: false, C: false, D: false };
              if (window.$gameSelfSwitches) {
                ssw.A = !!$gameSelfSwitches.value([mid, eid2, "A"]);
                ssw.B = !!$gameSelfSwitches.value([mid, eid2, "B"]);
                ssw.C = !!$gameSelfSwitches.value([mid, eid2, "C"]);
                ssw.D = !!$gameSelfSwitches.value([mid, eid2, "D"]);
              }
              evList.push({
                id: eid2,
                name: ed2 && ed2.name ? String(ed2.name) : "EV" + String(eid2),
                note: ed2 && ed2.note ? String(ed2.note).slice(0, 240) : "",
                x: ev2.x,
                y: ev2.y,
                erased: !!ev2._erased,
                has_page: !!page2,
                trigger: page2 ? (page2.trigger || 0) : -1,
                has_transfer: hasTransfer,
                self_switches: ssw,
              });
            }
          }
          pendingQueryResult = {
            req_id: cmd.reqId || 0,
            kind: "minimap",
            sub_tab: "minimap",
            total: evList.length,
            rows: [
              {
                map_id: mid,
                map_name: currentMapName(),
                width: mw,
                height: mh,
                grid: gridChars.join(""),
                events: evList,
              },
            ],
          };
          break;
        }
        case "setSelfSwitch": {
          if (!isGameReady() || !window.$gameSelfSwitches) break;
          var sMap = parseInt(cmd.mapId, 10) || $gameMap.mapId();
          var sEv = parseInt(cmd.eventId, 10);
          var sKey = String(cmd.key || "A");
          if (isFinite(sEv) && sEv >= 1 && (sKey === "A" || sKey === "B" || sKey === "C" || sKey === "D")) {
            $gameSelfSwitches.setValue([sMap, sEv, sKey], !!cmd.value);
            pendingToast = "事件 #" + sEv + " 独立开关 " + sKey + " → " + (cmd.value ? "ON" : "OFF");
          }
          break;
        }
        case "toggleAllSelfSwitches": {
          if (!isGameReady() || !window.$gameSelfSwitches) break;
          var tMap = parseInt(cmd.mapId, 10) || $gameMap.mapId();
          var tEv = parseInt(cmd.eventId, 10);
          if (isFinite(tEv) && tEv >= 1) {
            var ssKeys = ["A", "B", "C", "D"];
            for (var ki = 0; ki < ssKeys.length; ki++) {
              var curK = !!$gameSelfSwitches.value([tMap, tEv, ssKeys[ki]]);
              $gameSelfSwitches.setValue([tMap, tEv, ssKeys[ki]], !curK);
            }
            pendingToast = "已切换事件 #" + tEv + " 全部独立开关";
          }
          break;
        }
        case "startMapEvent": {
          if (!isGameReady() || !window.$gameMap) break;
          var seId = parseInt(cmd.eventId, 10);
          var seObj = isFinite(seId) ? $gameMap.event(seId) : null;
          if (seObj && typeof seObj.start === "function") {
            seObj.start();
            pendingToast = "已触发地图事件 #" + seId;
          } else {
            pendingToast = "未找到地图事件 #" + seId;
          }
          break;
        }
        case "queryEventDetail": {
          var qEvId = parseInt(cmd.eventId, 10);
          var qMid = isGameReady() && window.$gameMap ? $gameMap.mapId() : 0;
          var qEv = isGameReady() && window.$gameMap && isFinite(qEvId) ? $gameMap.event(qEvId) : null;
          var qData = qEv && typeof qEv.event === "function" ? qEv.event() : null;
          if (!qEv || !qData) {
            pendingQueryResult = {
              req_id: cmd.reqId || 0,
              kind: "eventDetail",
              sub_tab: "minimap",
              total: 0,
              rows: [],
            };
            break;
          }
          var CMD_NAMES = {
            0: "无",
            101: "显示文章",
            401: "文章内容",
            102: "显示选项",
            402: "选项分支",
            403: "选项取消",
            103: "数值输入",
            104: "物品选择",
            105: "滚动文字",
            108: "注释",
            408: "注释续行",
            111: "条件分歧",
            411: "否则",
            412: "分歧结束",
            112: "循环",
            413: "循环结束",
            113: "跳出循环",
            115: "中止事件",
            117: "公共事件",
            118: "标签",
            119: "跳转至标签",
            121: "控制开关",
            122: "控制变量",
            123: "控制独立开关",
            124: "控制计时器",
            125: "增减金钱",
            126: "增减物品",
            127: "增减武器",
            128: "增减防具",
            129: "增减队员",
            201: "传送玩家",
            203: "设置事件位置",
            205: "设置移动路径",
            211: "更改透明状态",
            212: "显示动画",
            213: "显示气泡图标",
            214: "暂时消除事件",
            221: "淡出屏幕",
            222: "淡入屏幕",
            223: "更改画面色调",
            224: "闪烁画面",
            225: "震动画面",
            230: "等待",
            231: "显示图片",
            232: "移动图片",
            235: "消除图片",
            241: "播放 BGM",
            242: "淡出 BGM",
            245: "播放 BGS",
            246: "淡出效果音",
            249: "播放 ME",
            250: "播放 SE",
            251: "停止 SE",
            301: "战斗处理",
            302: "商店处理",
            311: "增减 HP",
            312: "增减 MP",
            313: "更改状态",
            314: "完全恢复",
            315: "增减经验值",
            316: "增减等级",
            317: "增减能力值",
            318: "增减技能",
            351: "打开菜单",
            352: "打开存档",
            353: "游戏结束",
            354: "返回标题",
            355: "脚本",
            655: "脚本续行",
            356: "插件指令",
            357: "插件指令(MZ)",
          };
          var swNames = window.$dataSystem && $dataSystem.switches ? $dataSystem.switches : [];
          var varNames = window.$dataSystem && $dataSystem.variables ? $dataSystem.variables : [];
          var formatCmdDetail = function (cObj) {
            var code = cObj.code || 0;
            var ps = cObj.parameters || [];
            var tp = null;
            var detail = "";
            if (code === 401 || code === 108 || code === 408 || code === 355 || code === 655 || code === 356) {
              detail = String(ps[0] == null ? "" : ps[0]);
            } else if (code === 101) {
              detail = (ps[4] ? "说话人: " + ps[4] + " " : "") + (ps[0] ? "[" + ps[0] + ":" + ps[1] + "]" : "");
            } else if (code === 121) {
              var sws = ps[0];
              var swe = ps[1];
              var swNm = swNames[sws] || "";
              detail = (sws === swe ? "#" + sws + " " + swNm : "#" + sws + "~" + swe) + " = " + (ps[2] === 0 ? "ON" : "OFF");
            } else if (code === 122) {
              var vs = ps[0];
              var ve = ps[1];
              var ops = ["=", "+=", "-=", "*=", "/=", "%="];
              var opStr = ops[ps[2]] || "=";
              var vNm = varNames[vs] || "";
              var rhs = ps[3] === 0 ? String(ps[4]) : ps[3] === 1 ? "变量#" + ps[4] : JSON.stringify(ps.slice(3));
              detail = (vs === ve ? vs + ": " + vNm : vs + "~" + ve) + " " + opStr + " " + rhs + ";";
            } else if (code === 123) {
              detail = "独立开关 " + ps[0] + " = " + (ps[1] === 0 ? "ON" : "OFF");
            } else if (code === 117) {
              var ceObj = window.$dataCommonEvents ? $dataCommonEvents[ps[0]] : null;
              detail = "公共事件 #" + ps[0] + (ceObj && ceObj.name ? ": " + ceObj.name : "");
            } else if (code === 201) {
              if (ps[0] === 0) {
                var tmInfo = window.$dataMapInfos ? $dataMapInfos[ps[1]] : null;
                var tmName = tmInfo && tmInfo.name ? tmInfo.name : "";
                detail = "TP: " + ps[1] + (tmName ? ": " + tmName : "") + ", x:" + ps[2] + ", y:" + ps[3];
                tp = { map_id: ps[1], x: ps[2], y: ps[3] };
              } else {
                detail = "变量传送: " + JSON.stringify(ps);
              }
            } else if (code === 111) {
              if (ps[0] === 0) {
                detail = "开关 #" + ps[1] + " (" + (swNames[ps[1]] || "") + ") == " + (ps[2] === 0 ? "ON" : "OFF");
              } else if (ps[0] === 1) {
                var cmp = ["==", ">=", "<=", ">", "<", "!="][ps[4]] || "?";
                detail = "变量 #" + ps[1] + " (" + (varNames[ps[1]] || "") + ") " + cmp + " " + (ps[2] === 0 ? ps[3] : "变量#" + ps[3]);
              } else if (ps[0] === 2) {
                detail = "独立开关 " + ps[1] + " == " + (ps[2] === 0 ? "ON" : "OFF");
              } else if (ps[0] === 12) {
                detail = "脚本: " + String(ps[1] || "");
              } else {
                detail = JSON.stringify(ps);
              }
            } else if (code === 0) {
              detail = "";
            } else {
              try {
                detail = JSON.stringify(ps);
              } catch (_) {
                detail = "";
              }
            }
            return {
              code: code,
              title: CMD_NAMES[code] || ("指令 " + code),
              detail: String(detail || "").slice(0, 320),
              tp: tp,
            };
          };

          var activePage = typeof qEv.page === "function" ? qEv.page() : null;
          var pagesOut = [];
          var rawPages = Array.isArray(qData.pages) ? qData.pages : [];
          for (var pi = 0; pi < rawPages.length; pi++) {
            var pg = rawPages[pi];
            if (!pg) continue;
            var conds = [];
            var c = pg.conditions || {};
            if (c.switch1Valid) {
              conds.push({
                kind: "switch",
                label: "开关1",
                id: c.switch1Id,
                name: swNames[c.switch1Id] || "",
                current: !!$gameSwitches.value(c.switch1Id),
              });
            }
            if (c.switch2Valid) {
              conds.push({
                kind: "switch",
                label: "开关2",
                id: c.switch2Id,
                name: swNames[c.switch2Id] || "",
                current: !!$gameSwitches.value(c.switch2Id),
              });
            }
            if (c.variableValid) {
              conds.push({
                kind: "variable",
                label: "变量",
                id: c.variableId,
                name: varNames[c.variableId] || "",
                want: c.variableValue,
                current: $gameVariables.value(c.variableId),
              });
            }
            if (c.selfSwitchValid) {
              conds.push({
                kind: "selfSwitch",
                label: "独立开关",
                key: c.selfSwitchCh || "A",
                current: window.$gameSelfSwitches
                  ? !!$gameSelfSwitches.value([qMid, qEvId, c.selfSwitchCh || "A"])
                  : false,
              });
            }
            if (c.itemValid) {
              var cIt = window.$dataItems ? $dataItems[c.itemId] : null;
              conds.push({
                kind: "item",
                label: "物品",
                id: c.itemId,
                name: cIt && cIt.name ? cIt.name : "",
                current: cIt ? $gameParty.hasItem(cIt) : false,
              });
            }
            if (c.actorValid) {
              var cAc = window.$dataActors ? $dataActors[c.actorId] : null;
              conds.push({
                kind: "actor",
                label: "角色",
                id: c.actorId,
                name: cAc && cAc.name ? cAc.name : "",
                current: $gameParty.members().some(function (m) { return m.actorId() === c.actorId; }),
              });
            }
            var cmdList = [];
            var rawList = Array.isArray(pg.list) ? pg.list : [];
            var maxCmds = Math.min(rawList.length, 500);
            for (var ci2 = 0; ci2 < maxCmds; ci2++) {
              var fm = formatCmdDetail(rawList[ci2]);
              cmdList.push({
                index: ci2,
                indent: rawList[ci2].indent || 0,
                code: fm.code,
                title: fm.title,
                detail: fm.detail,
                tp: fm.tp,
              });
            }
            pagesOut.push({
              page_index: pi,
              active: pg === activePage,
              trigger: pg.trigger || 0,
              list_len: rawList.length,
              conditions: conds,
              commands: cmdList,
            });
          }
          var ssw2 = { A: false, B: false, C: false, D: false };
          if (window.$gameSelfSwitches) {
            ssw2.A = !!$gameSelfSwitches.value([qMid, qEvId, "A"]);
            ssw2.B = !!$gameSelfSwitches.value([qMid, qEvId, "B"]);
            ssw2.C = !!$gameSelfSwitches.value([qMid, qEvId, "C"]);
            ssw2.D = !!$gameSelfSwitches.value([qMid, qEvId, "D"]);
          }
          pendingQueryResult = {
            req_id: cmd.reqId || 0,
            kind: "eventDetail",
            sub_tab: "minimap",
            total: pagesOut.length,
            rows: [
              {
                map_id: qMid,
                id: qEvId,
                name: qData.name ? String(qData.name) : "EV" + String(qEvId),
                note: qData.note ? String(qData.note) : "",
                x: qEv.x,
                y: qEv.y,
                self_switches: ssw2,
                pages: pagesOut,
              },
            ],
          };
          break;
        }
        case "runEventFromIndex": {
          if (!isGameReady() || !window.$gameMap || !$gameMap._interpreter) break;
          var rEvId = parseInt(cmd.eventId, 10);
          var rPageIdx = parseInt(cmd.pageIndex, 10) || 0;
          var rCmdIdx = parseInt(cmd.cmdIndex, 10) || 0;
          var rEv = isFinite(rEvId) ? $gameMap.event(rEvId) : null;
          var rData = rEv && typeof rEv.event === "function" ? rEv.event() : null;
          var rPage = rData && Array.isArray(rData.pages) ? rData.pages[rPageIdx] : null;
          if (rPage && Array.isArray(rPage.list) && rCmdIdx < rPage.list.length) {
            var subList = rPage.list.slice(rCmdIdx);
            $gameMap._interpreter.setup(subList, rEvId);
            pendingToast = "已从 #" + rEvId + " Page " + rPageIdx + " 第 " + rCmdIdx + " 行开始执行";
          } else {
            pendingToast = "未找到对应事件指令";
          }
          break;
        }
        case "queryMaps": {
          var mq = String(cmd.query || "").trim().toLowerCase();
          var mrows = [];
          var mtotal = 0;
          if (window.$dataMapInfos) {
            for (var mi = 1; mi < $dataMapInfos.length; mi++) {
              var minfo = $dataMapInfos[mi];
              if (!minfo) continue;
              var mname = minfo.name || ("Map " + minfo.id);
              if (mq && mname.toLowerCase().indexOf(mq) === -1 && String(minfo.id).indexOf(mq) === -1) continue;
              mtotal++;
              if (mrows.length < 400) {
                mrows.push({ id: minfo.id, name: mname, parent_id: minfo.parentId || 0 });
              }
            }
          }
          var curEvents = [];
          if (isGameReady() && window.$gameMap && typeof $gameMap.events === "function") {
            var mapEvs = $gameMap.events();
            for (var mei = 0; mei < mapEvs.length && curEvents.length < 120; mei++) {
              var evObj = mapEvs[mei];
              if (!evObj) continue;
              var evData = typeof evObj.event === "function" ? evObj.event() : null;
              curEvents.push({
                id: evObj.eventId(),
                name: evData && evData.name ? evData.name : ("Event #" + evObj.eventId()),
                x: evObj.x,
                y: evObj.y,
              });
            }
          }
          pendingQueryResult = {
            req_id: cmd.reqId || 0,
            kind: "maps",
            sub_tab: "maps",
            total: mtotal,
            rows: mrows,
            map_events: curEvents,
          };
          break;
        }
        case "teleportMap": {
          if (!isGameReady()) { pendingToast = "请先进入游戏存档"; break; }
          var tMap = parseInt(cmd.mapId, 10);
          var tX = parseInt(cmd.x, 10);
          var tY = parseInt(cmd.y, 10);
          if (!isFinite(tMap) || tMap < 1) tMap = $gameMap.mapId();
          if (!isFinite(tX) || tX < 0) tX = 1;
          if (!isFinite(tY) || tY < 0) tY = 1;
          if (tMap === $gameMap.mapId()) {
            $gamePlayer.locate(tX, tY);
          } else {
            $gamePlayer.reserveTransfer(tMap, tX, tY, 2, 0);
            if (window.SceneManager && window.Scene_Map && !(SceneManager._scene instanceof Scene_Map)) {
              SceneManager.goto(Scene_Map);
            }
          }
          pendingToast = "已传送至地图 #" + tMap + " (" + tX + ", " + tY + ")";
          break;
        }

        // --- Common Events ---
        case "queryCommonEvents": {
          var ceq = String(cmd.query || "").trim().toLowerCase();
          var cerows = [];
          var cetotal = 0;
          if (window.$dataCommonEvents) {
            for (var ci = 1; ci < $dataCommonEvents.length; ci++) {
              var ce = $dataCommonEvents[ci];
              if (!ce) continue;
              var cname = ce.name || "";
              if (!cname && !ceq) continue;
              if (ceq && cname.toLowerCase().indexOf(ceq) === -1 && String(ce.id).indexOf(ceq) === -1) continue;
              cetotal++;
              if (cerows.length < 300) {
                cerows.push({
                  id: ce.id,
                  name: cname || ("公共事件 #" + ce.id),
                  trigger: ce.trigger || 0,
                  switch_id: ce.switchId || 0,
                });
              }
            }
          }
          pendingQueryResult = {
            req_id: cmd.reqId || 0,
            kind: "commonEvents",
            sub_tab: "commonEvents",
            total: cetotal,
            rows: cerows,
          };
          break;
        }
        case "runCommonEvent": {
          if (!isGameReady() || !window.$gameTemp) { pendingToast = "请先进入游戏存档"; break; }
          var ceId = parseInt(cmd.id, 10);
          if (isFinite(ceId) && ceId >= 1) {
            $gameTemp.reserveCommonEvent(ceId);
            pendingToast = "已触发公共事件 #" + ceId;
          }
          break;
        }

        // --- Current Event Inspector & Debug ---
        case "inspectCurrentEvent": {
          var info = {
            scene: currentSceneName(),
            map_id: isGameReady() && window.$gameMap ? $gameMap.mapId() : 0,
            map_name: currentMapName(),
            player_x: isGameReady() ? $gamePlayer.x : 0,
            player_y: isGameReady() ? $gamePlayer.y : 0,
            running: false,
            event_id: 0,
            index: 0,
            list_len: 0,
            current_code: 0,
            current_params: "",
          };
          if (isGameReady() && window.$gameMap && $gameMap._interpreter) {
            var interp = $gameMap._interpreter;
            info.running = typeof interp.isRunning === "function" ? !!interp.isRunning() : false;
            info.event_id = interp._eventId || 0;
            info.index = interp._index || 0;
            info.list_len = interp._list ? interp._list.length : 0;
            if (interp._list && interp._list[interp._index]) {
              var curCmd = interp._list[interp._index];
              info.current_code = curCmd.code || 0;
              try {
                info.current_params = JSON.stringify(curCmd.parameters || []).slice(0, 300);
              } catch (_) {}
            }
          }
          pendingQueryResult = {
            req_id: cmd.reqId || 0,
            kind: "eventInfo",
            sub_tab: "debug",
            total: 1,
            rows: [info],
          };
          break;
        }
        case "openDevTools": {
          try {
            if (window.nw && nw.Window && typeof nw.Window.get === "function") {
              nw.Window.get().showDevTools();
              pendingToast = "已打开游戏开发者控制台 (DevTools)";
            } else if (window.require) {
              var gui = window.require("nw.gui");
              if (gui && gui.Window) {
                gui.Window.get().showDevTools();
                pendingToast = "已打开游戏开发者控制台";
              }
            } else {
              pendingToast = "当前运行环境不支持直接唤起 DevTools";
            }
          } catch (derr) {
            pendingToast = "打开 DevTools 失败：" + (derr && derr.message ? derr.message : String(derr));
          }
          break;
        }
        case "resetBgm": {
          try {
            if (window.AudioManager) {
              AudioManager.stopBgm();
              if (isGameReady() && window.$gameMap && typeof $gameMap.autoplay === "function") {
                $gameMap.autoplay();
              }
              pendingToast = "已重新初始化 BGM 播放";
            }
          } catch (_) {}
          break;
        }
        case "reloadTranslation": {
          fetchLiveTranslations(!!cmd.silent);
          break;
        }
        case "evalJs": {
          var codeStr = String(cmd.code || "");
          var outStr = "";
          var ok = true;
          try {
            var evalRes = (0, eval)(codeStr);
            if (typeof evalRes === "undefined") outStr = "undefined";
            else if (typeof evalRes === "string") outStr = evalRes;
            else {
              try {
                outStr = JSON.stringify(evalRes, null, 2);
              } catch (_) {
                outStr = String(evalRes);
              }
            }
          } catch (eErr) {
            ok = false;
            outStr = (eErr && eErr.stack) ? String(eErr.stack) : String(eErr);
          }
          pendingQueryResult = {
            req_id: cmd.reqId || 0,
            kind: "evalResult",
            sub_tab: "debug",
            total: 1,
            rows: [{ ok: ok, output: String(outStr || "").slice(0, 4000) }],
          };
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
      setTimeout(function () {
        fetchLiveTranslations(true);
      }, 650);
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
})();
