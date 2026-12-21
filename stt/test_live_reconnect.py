"""No-network regression tests for the Gemini Live voice script (pipecat_voice.py)."""
import asyncio
import json
import os
import sys
from pathlib import Path
import queue
import threading
import unittest
from contextlib import ExitStack
from types import SimpleNamespace
from unittest.mock import AsyncMock, MagicMock, patch

import pipecat_voice as voice


class LiveReconnectTest(unittest.IsolatedAsyncioTestCase):
    async def run_mock_live(self, lines, events, runner, task_class):
        devices = []
        def open_transport(_params):
            if devices:
                devices[-1]._pyaudio.terminate.assert_called_once_with()
            devices.append(MagicMock())
            return devices[-1]

        with ExitStack() as mocks:
            for name, value in {
                "emit": events.append, "load_gemini_key_pool": lambda: [
                    {"slot": 1, "key": "fixture"}, {"slot": 2, "key": "fixture"}],
                "SteadyAudioTransport": open_transport, "SileroVADAnalyzer": MagicMock(),
                "LLMUserAggregatorParams": MagicMock(), "LLMContextAggregatorPair": MagicMock(),
                "Pipeline": list, "PipelineTask": task_class, "PipelineRunner": lambda **kwargs: runner,
            }.items():
                mocks.enter_context(patch.object(voice, name, value))
            mocks.enter_context(patch.object(voice.sys, "stdin", SimpleNamespace(readline=lines.get)))
            try:
                await asyncio.wait_for(voice.run_pipeline(), 8)
            finally:
                lines.put("")
        for device in devices:
            device._pyaudio.terminate.assert_called_once_with()

    async def test_text_survives_unready_session_and_key_switch(self):
        lines = queue.Queue()
        events = []
        attempts = []
        received = []
        for cmd in ({"op": "switch_key", "slot": "invalid"}, {"op": "switch_key", "slot": 1},
                    {"op": "text", "text": "first"}, {"op": "switch_key", "slot": 2},
                    {"op": "text", "text": "second"}):
            lines.put(json.dumps(cmd))

        class Task:
            def __init__(self, pipeline, **kwargs):
                self_case.assertIsNone(kwargs["idle_timeout_secs"])
                self.service = pipeline[3]
                self.finished = asyncio.Event()

            async def queue_frame(self, frame):
                if isinstance(frame, (voice.CancelFrame, voice.EndFrame)):
                    self.finished.set()

        async def send_realtime_input(*, text):
            received.append(text)
            if len(received) == 2:
                lines.put('{"op":"stop"}')

        class Runner:
            async def run(self, task):
                attempts.append(task)
                if len(attempts) == 2:
                    session = SimpleNamespace(send_realtime_input=send_realtime_input)
                    await task.service._handle_session_ready(session)
                    await asyncio.sleep(0)
                    self_case.assertFalse(any(e["event"] == "ready" for e in events))
                    self_case.assertEqual(received, [])
                    task.service._context = voice.LLMContext([])
                    await task.service._create_initial_response()
                await asyncio.wait_for(task.finished.wait(), 4)

        self_case = self
        await self.run_mock_live(lines, events, Runner(), Task)
        self.assertEqual(received, ["first", "second"])
        self.assertEqual([e["slot"] for e in events if e["event"] == "active_key"], [1, 2])
        self.assertEqual(sum(e["event"] == "ready" for e in events), 1)
        self.assertFalse([e for e in events if e["event"] == "error"])

    async def test_slow_tool_survives_receipt_limit_and_callback_timeout(self):
        tools = voice.VoiceToolCalls()
        callback = AsyncMock(side_effect=TimeoutError("consumer failed"))
        with patch.object(voice, "emit"):
            slow = asyncio.create_task(tools.call("slow", {}, SimpleNamespace(result_callback=callback)))
            await asyncio.sleep(0)
            for i in range(14):
                fast = asyncio.create_task(tools.call("fast", {}, SimpleNamespace(result_callback=AsyncMock())))
                await asyncio.sleep(0)
                tools.complete(f"tc_{i+2}", {"output": "ok"})
                await fast
            self.assertIn("tc_1", tools.active)
            tools.complete("tc_1", {"output": "finished"})
            with self.assertRaisesRegex(TimeoutError, "consumer failed"):
                await slow
            callback.assert_awaited_once_with({"output": "finished", "is_error": False})
            self.assertEqual(tools.recent["tc_1"]["status"], "returned")
            self.assertEqual(len(tools.recent), 12)

            interrupted = asyncio.create_task(tools.call("slow", {}, SimpleNamespace(result_callback=AsyncMock())))
            await asyncio.sleep(0)
            interrupted.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await interrupted
            self.assertEqual(tools.recent["tc_16"]["status"], "wait ended, outcome unknown")
            tools.complete("tc_16", {"output": "late result"})
            self.assertEqual(tools.recent["tc_16"]["output"], "late result")
            self.assertFalse(tools.pending)

    def test_bad_slot_does_not_hide_other_keys(self):
        entries = [{"key": "a", "slot": "1"}, {"key": "bad", "slot": "?"}, {"key": None, "slot": 3},
                   {"key": "b", "slot": 2}, {"key": "duplicate", "slot": 2}]
        with patch.dict(os.environ, {"PIPECAT_GEMINI_KEYS": json.dumps(entries)}):
            self.assertEqual(voice.load_gemini_key_pool(), [{"key": "a", "slot": 1}, {"key": "b", "slot": 2}])
        with patch.dict(os.environ, {"PIPECAT_GEMINI_KEYS": "broken", "PIPECAT_GEMINI_ACTIVE_SLOT": "?",
                                    "GEMINI_API_KEY": "fallback"}):
            self.assertEqual(voice.load_gemini_key_pool(), [{"slot": 1, "key": "fallback"}])

    async def test_audio_startup_failure_signals_stop_once(self):
        events = []
        with patch.object(voice, "emit", events.append), patch.object(voice, "_resolve_input_device_index", return_value=None), \
                patch.object(voice, "SteadyAudioTransport", side_effect=OSError("fixture device unavailable")):
            await voice.run_pipeline()
        self.assertEqual([event["event"] for event in events], ["error", "stopped"])
        self.assertIn("fixture device unavailable", events[0]["error"])

    @unittest.skipUnless(os.name == "nt", "Windows host pipe")
    async def test_windows_pipe_fragmented_unicode_and_cancel_while_writer_open(self):
        script = """
import asyncio, json, sys
import pipecat_voice as voice
async def run():
    lines = voice._command_lines(sys.stdin)
    message = json.loads(await anext(lines))
    assert message["text"] == chr(0x0939) * 70000
    reader = asyncio.create_task(anext(lines))
    await asyncio.sleep(.05)
    reader.cancel()
    await asyncio.gather(reader, return_exceptions=True)
    await lines.aclose()
asyncio.run(run())
"""
        child = await asyncio.create_subprocess_exec(sys.executable, "-c", script,
            cwd=Path(voice.__file__).parent, stdin=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE)
        try:
            data = json.dumps({"text": chr(0x0939) * 70000}, ensure_ascii=False).encode("utf-8") + b"\r\n"
            child.stdin.write(data[:11])
            await child.stdin.drain()
            child.stdin.write(data[11:])
            await asyncio.wait_for(child.stdin.drain(), 10)
            code = await asyncio.wait_for(child.wait(), 8)
            self.assertEqual(code, 0, (await child.stderr.read()).decode(errors="replace"))
        finally:
            child.stdin.close()
            if child.returncode is None:
                child.kill()
                await child.wait()

    def test_a_retired_live_model_is_replaced_by_the_newest_for_talking(self):
        names = ["gemini-3.8-live", "gemini-4-live", "gemini-4-live-translate", "gemini-4.1-live-extended-thinking",
                 "gemini-3.1-flash-live-preview", "gemini-2.5-flash-native-audio-latest", "gemini-5-robotics-live", "gemini-4-neon"]
        self.assertEqual(voice._newest_live_model(names, set()), "gemini-4-live")
        self.assertEqual(voice._newest_live_model(names, {"gemini-4-live"}), "gemini-3.8-live")
        self.assertEqual(voice._newest_live_model(["gemini-4-neon"], set()), None)
        self.assertTrue(voice._model_is_gone("models/a is not found for API version v1alpha, or is not supported for bidiGenerateContent"))
        self.assertFalse(voice._model_is_gone("The requested file was not found"))

    def test_gemini_errors_are_told_in_plain_words(self):
        self.assertIn("Models page", voice._friendly_error("400 INVALID_ARGUMENT. API key not valid."))
        self.assertIn("Models page", voice._friendly_error("403 PERMISSION_DENIED"))
        self.assertIn("limit", voice._friendly_error("429 RESOURCE_EXHAUSTED: quota exceeded"))
        self.assertIn("busy", voice._friendly_error("503 UNAVAILABLE"))
        self.assertIn("internet", voice._friendly_error("[Errno 11001] getaddrinfo failed"))
        self.assertEqual(voice._friendly_error("setup failed"), "setup failed")
        self.assertEqual(voice._friendly_error("tool 4012 returned"), "tool 4012 returned")

    def test_echo_reference_uses_only_recent_samples_after_wrap(self):
        ref = voice._SharedEchoRef(capacity_samples=8)
        self.assertEqual(ref.reference_rms(5), 0)
        ref.push_24k(voice.np.full(12, 16384, dtype=voice.np.int16).tobytes())
        ref.push_24k(voice.np.zeros(3, dtype=voice.np.int16).tobytes())
        self.assertEqual(ref.reference_rms(2), 0)
        self.assertEqual(ref.reference_rms(0), 0)
        self.assertAlmostEqual(ref.reference_rms(100), (6 * 0.25 / 8) ** 0.5, places=6)

    async def test_explicit_stop_preempts_queued_text_and_key_switch(self):
        queue = voice.VoiceCommandQueue()
        for cmd in ({"op": "screen_share", "enabled": True}, {"op": "video_frame"},
                    {"op": "text", "text": "queued"}, {"op": "switch_key", "slot": 2},
                    {"op": "stop"}):
            queue.put(cmd)
        self.assertEqual(await queue.get(), {"op": "stop"})

    async def test_error_routing_retains_tool_session_and_stops_for_bad_settings(self):
        from google.genai.errors import APIError
        lines, events, attempts = queue.Queue(), [], []
        case = self
        class Task:
            def __init__(self, pipeline, **kwargs):
                self.service = pipeline[3]
                self.bridge = pipeline[1]
                self.finished = asyncio.Event()

            async def queue_frame(self, frame):
                if isinstance(frame, voice.CancelFrame):
                    self.finished.set()

        class Runner:
            async def run(self, task):
                attempts.append(task)
                case.assertLessEqual(len(attempts), 2)
                if len(attempts) == 1:
                    for frame in [
                        voice.ErrorFrame("microphone permission denied", processor=task.bridge),
                        voice.ErrorFrame("invalid tool arg 15004", processor=task.service,
                                         category=voice.ErrorCategory.APPLICATION),
                        voice.ErrorFrame("user content filtered", processor=task.service,
                                         category=voice.ErrorCategory.CONTENT_FILTERED),
                    ]:
                        case.assertFalse(task.bridge._on_error(frame))
                    exc = APIError(400, {"error": {"details": [{"reason": "API_KEY_INVALID"}]}})
                    category = voice.ErrorCategory.INVALID_REQUEST
                else:
                    exc = APIError(404, {"error": {"message": "model missing"}})
                    category = voice.ErrorCategory.UNKNOWN
                frame = voice.ErrorFrame("setup failed", processor=task.service, exception=exc, category=category)
                case.assertTrue(task.bridge._on_error(frame))
                await asyncio.wait_for(task.finished.wait(), 2)

        await self.run_mock_live(lines, events, Runner(), Task)
        self.assertEqual([e["slot"] for e in events if e["event"] == "active_key"], [1, 2])
        self.assertEqual(events[-2:], [{"event":"error", "error":"setup failed"}, {"event":"stopped"}])

    @unittest.skipUnless(os.name == "nt", "Windows capture endpoints")
    def test_microphone_endpoint_selects_input_and_rejects_missing_or_ambiguous_matches(self):
        import pyaudio
        audio = MagicMock()
        audio.get_host_api_info_by_type.return_value = {"index": 0}
        devices = [{"index": 0, "name": "default", "hostApi": 0, "maxInputChannels": 1},
                   {"index": 1, "name": "Headset", "hostApi": 0, "maxInputChannels": 0},
                   {"index": 2, "name": "Headset", "hostApi": 0, "maxInputChannels": 1}]
        audio.get_device_count.return_value = len(devices)
        audio.get_device_info_by_index.side_effect = devices.__getitem__
        with patch.object(pyaudio, "PyAudio", return_value=audio), patch.dict(os.environ, {"PIPECAT_INPUT_DEVICE":"{chosen}"}):
            with patch.object(voice, "_wave_input_names", return_value={"{chosen}":"headset"}):
                self.assertEqual(voice._resolve_input_device_index(), 2)
            with patch.object(voice, "_wave_input_names", return_value={}):
                with self.assertRaisesRegex(RuntimeError, "unavailable"):
                    voice._resolve_input_device_index()
            with patch.object(voice, "_wave_input_names", return_value={"{chosen}":"headset", "{other}":"headset"}):
                with self.assertRaisesRegex(RuntimeError, "Multiple"):
                    voice._resolve_input_device_index()
        self.assertEqual(audio.terminate.call_count, 3)

    async def test_local_setup_failure_releases_device_without_rotating_keys(self):
        lines, events = queue.Queue(), []
        def fail_task(*args, **kwargs):
            raise RuntimeError("fixture setup failed")
        await self.run_mock_live(lines, events, None, fail_task)
        self.assertEqual([e["slot"] for e in events if e["event"] == "active_key"], [1])
        self.assertIn("fixture setup failed", events[-2]["error"])
        self.assertEqual(events[-1]["event"], "stopped")

    async def test_bad_frame_preserves_last_valid_image_and_control_order(self):
        pending = voice.VoiceCommandQueue()
        pending.put({"op": "screen_share", "enabled": True})
        valid = {"op": "video_frame", "w": 1, "h": 1, "rgb_b64": "AQID"}
        pending.put(valid)
        for invalid in ({"w": "bad"}, {"h": True}, {"rgb_b64": "@@@@"},
                        {"rgb_b64": "AQ=="}, {"rgb_b64": []}, {"w": 999999999}):
            pending.put({**valid, **invalid})
        pending.put({"op": "text", "text": []})
        pending.put({"op": "text", "text": "next"})
        self.assertEqual((await pending.get())["op"], "screen_share")
        self.assertEqual((await pending.get())["text"], "next")
        self.assertEqual(await pending.get(), {"op": "video_frame", "rgb": bytes([1, 2, 3]), "size": (1, 1)})
        pending.put({"op": "screen_share", "enabled": False})
        pending.put({"op": "screen_share", "enabled": "false"})
        pending.put(valid)
        self.assertFalse((await pending.get())["enabled"])
        pending.put({"op": "stop"})
        self.assertIsNone(pending._frame)

    async def test_state_updates_wait_for_ready_and_preserve_text_order(self):
        commands = voice.VoiceCommandQueue()
        for op, text in [("context_update", "old"), ("context_update", "current"),
                         ("text", "question"), ("context_update", "later")]:
            commands.put({"op": op, "text": text})
        commands.put({"op": "switch_key", "slot": 2})
        self.assertEqual((await commands.get(lambda: False))["op"], "switch_key")
        self.assertEqual([(await commands.get())["text"] for _ in range(3)],
                         ["current", "question", "later"])

    async def test_playback_stop_preserves_mute_status(self):
        events = []
        bridge = voice.TranscriptBridge("model", idle_status=lambda: "Mic muted")
        with patch.object(voice.FrameProcessor, "process_frame", new_callable=AsyncMock), \
                patch.object(bridge, "push_frame", new_callable=AsyncMock), patch.object(voice, "emit", events.append):
            await bridge.process_frame(voice.BotStoppedSpeakingFrame(), voice.FrameDirection.UPSTREAM)
        self.assertEqual(events, [{"event": "status", "status": "Mic muted"}])

    async def test_bad_video_command_does_not_reconnect_or_block_next_image(self):
        lines, events, frames = queue.Queue(), [], []
        class Task:
            def __init__(self, pipeline, **kwargs):
                self.service = pipeline[3]
                self.finished = asyncio.Event()

            async def queue_frame(self, frame):
                if isinstance(frame, voice.InputImageRawFrame):
                    frames.append((frame.size, frame.image))
                    lines.put('{"op":"stop"}')
                elif isinstance(frame, (voice.CancelFrame, voice.EndFrame)):
                    self.finished.set()

        class Runner:
            async def run(self, task):
                await task.service._handle_session_ready(SimpleNamespace())
                task.service._context = voice.LLMContext([])
                await task.service._create_initial_response()
                for cmd in ({"op": "screen_share", "enabled": True},
                            {"op": "video_frame", "w": "broken", "h": 1, "rgb_b64": "AAAA"},
                            {"op": "switch_key", "slot": 1.5},
                            {"op": "video_frame", "w": 1, "h": 1, "rgb_b64": "AQID"}):
                    lines.put(json.dumps(cmd))
                await asyncio.wait_for(task.finished.wait(), 2)

        await self.run_mock_live(lines, events, Runner(), Task)
        self.assertEqual(frames, [((1, 1), bytes([1, 2, 3]))])
        self.assertEqual([e["slot"] for e in events if e["event"] == "active_key"], [1])
        self.assertFalse([e for e in events if e["event"] == "error"])
