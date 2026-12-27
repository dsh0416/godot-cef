extends Node

# Regression for #303. A system-output sound during CEF startup must not count
# as playback through the browser's AudioStreamGenerator in Godot.
var browser: Object
var player: AudioStreamPlayer3D
var capture := AudioEffectCapture.new()


func _ready() -> void:
	call_deferred("run")


func run() -> void:
	var kind := OS.get_environment("GDCEF_CLASS")
	browser = ClassDB.instantiate(kind)
	browser.set("enable_accelerated_osr", true) # Dummy must fall back to software.
	browser.set("url", OS.get_environment("GDCEF_ORIGIN") + "/audio")
	if not browser.call("is_audio_capture_enabled"):
		fail("Audio capture must be enabled before browser creation")
		return
	# Exercise the pre-init branch, before adding the node or allowing the
	# standalone resource's deferred browser creation to run.
	var stream := browser.call("create_audio_stream") as AudioStreamGenerator
	var mix_rate := AudioServer.get_mix_rate()
	if mix_rate != 44100 or stream == null or stream.mix_rate != mix_rate:
		fail("Pre-init stream must use the project's 44100 Hz Godot mix rate")
		return
	if kind == "CefTexture2D":
		browser.set("texture_size", Vector2i(256, 192))
		var material := StandardMaterial3D.new()
		material.albedo_texture = browser as Texture2D
		var mesh := MeshInstance3D.new()
		mesh.mesh = QuadMesh.new()
		mesh.material_override = material
		add_child(mesh)
	else:
		var node := browser as TextureRect
		node.size = Vector2(256, 192)
		add_child(node)

	var camera := Camera3D.new()
	camera.position.z = 2
	add_child(camera)
	player = AudioStreamPlayer3D.new()
	add_child(player)
	capture.buffer_length = 1.0
	var bus := AudioServer.bus_count
	AudioServer.add_bus()
	AudioServer.set_bus_name(bus, "Browser")
	AudioServer.add_bus_effect(bus, capture)
	player.bus = "Browser"
	player.stream = stream
	player.play()

	var passed := await measure_burst(1)
	if passed:
		browser.call("eval", "playBurst()")
		passed = await measure_burst(2)

	player.stop()
	player.stream = null
	# Allow the audio thread to release the generator's 100 ms buffer.
	await get_tree().create_timer(0.15).timeout
	AudioServer.remove_bus(bus)
	if kind == "CefTexture2D":
		browser.call("shutdown")
		if browser.call("has_audio_data") or browser.call("get_audio_buffer_size") != 0:
			push_error("Shutdown retained captured audio")
			passed = false
	else:
		(browser as Node).queue_free()
	browser = null
	await get_tree().process_frame
	if passed:
		print("GDCEF_PASS")
	get_tree().quit(0 if passed else 1)


func measure_burst(index: int) -> bool:
	# A cold first launch also loads CEF and starts its audio service.
	var deadline := Time.get_ticks_msec() + (35000 if index == 1 else 12000)
	var rate := AudioServer.get_mix_rate()
	var pushed := 0
	var heard := 0
	var quiet := 0
	var saw_data := false
	while Time.get_ticks_msec() < deadline:
		await get_tree().process_frame
		if not player.has_stream_playback():
			continue
		var playback := player.get_stream_playback() as AudioStreamGeneratorPlayback
		var queued: int = browser.call("get_audio_buffer_size")
		if queued > 100:
			push_error("CEF packet queue exceeded its 100-packet bound")
			return false
		if queued > 0 and browser.call("has_audio_data"):
			saw_data = true
		pushed += int(browser.call("push_audio_to_playback", playback))
		# Count actual mixed samples, independent of the host's frame cadence.
		var available := capture.get_frames_available()
		if available == 0:
			continue
		for frame in capture.get_buffer(available):
			if maxf(absf(frame.x), absf(frame.y)) > 0.005:
				heard += 1
				quiet = 0
			else:
				quiet += 1
		if saw_data and pushed >= rate * 0.1 and heard >= rate * 0.05 and quiet >= rate * 0.35:
			print("Audio burst %d: pushed=%d audible=%d silent=%d" % [index, pushed, heard, quiet])
			return true
	push_error("Audio burst %d timed out: data=%s pushed=%d audible=%d silent=%d" % [
		index, saw_data, pushed, heard, quiet
	])
	return false


func fail(reason: String) -> void:
	if browser is Node:
		browser.free()
	else:
		browser.call("shutdown")
	push_error(reason)
	get_tree().quit(1)
