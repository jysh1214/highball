# What the esp32_micropython example has the ESP32 do, in MicroPython: an LED
# on GPIO2 blinks twice a second, and the presses of a button to ground on
# GPIO4 are counted and printed.
#
# The example types this at MicroPython's prompt, in paste mode, and then
# writes it to the board's flash under this name: MicroPython runs a main.py
# by itself every time it starts.
from machine import Pin, Timer

led = Pin(2, Pin.OUT)
# The pin's own pull-up holds it high while nobody presses.
button = Pin(4, Pin.IN, Pin.PULL_UP)
presses = 0


def pressed(pin):
    global presses
    presses += 1
    print("press", presses)


# Both go on by themselves from here: the prompt is back, and can be typed at.
button.irq(pressed, Pin.IRQ_FALLING)
blink = Timer(0)
blink.init(period=250, callback=lambda timer: led.toggle())
print("blinking the LED on GPIO2, counting the button on GPIO4")
