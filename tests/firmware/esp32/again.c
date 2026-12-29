/* Start again by software, twice, another way each time, and say at every
   start why the ESP32 started and what it finds as it was left.

   A start prints one line before it touches anything, as

       again: start 2, reset 12: GPIO2 driven high, GPIO4 pulled up

   The number of the start is kept in KEPT, which nothing but the power
   going sets back. The reset is why the processor started, by the ROM's
   numbers. GPIO2 is as the registers of the pins have it ("let go",
   "driven low" or "driven high"), and GPIO4 as the register of its pulls
   has it ("pulled up", "pulled down" or "not pulled"). Then:

       start 1   (reset 1, the power: GPIO2 let go, GPIO4 pulled down)
                 drives GPIO2 high and pulls GPIO4 up, and a millisecond
                 later resets the first processor alone: a reset of a
                 processor and not of the chip, which is what esp_restart()
                 of Espressif's own libraries makes, leaves the pins as
                 they are
       start 2   (reset 12: GPIO2 driven high, GPIO4 pulled up)
                 a millisecond later restarts the whole chip, with
                 restart(): that lets go of every pin, and keeps the pulls
                 of the pins that have them where GPIO4 has its
       start 3   (reset 3: GPIO2 let go, GPIO4 pulled up)
                 prints "done", and ends

   Between a reset and the next start the ROM loads the program again,
   which takes it 300 ms of highball's time, and says so itself
   ("rst:0xc (SW_CPU_RESET)", "rst:0x3 (SW_RESET)"). */
#include "esp32.h"

int main(void) {
    int pulls_at;
    uint32_t pulls = *pin_rtc_pulls(4, &pulls_at) >> pulls_at & 3;
    uint32_t start = ++KEPT;

    print("again: start ");
    print_number(start);
    print(", reset ");
    print_number(started_by());
    print(": GPIO2 ");
    if (!(GPIO_ENABLE(0) & 1u << 2)) print("let go");
    else print(GPIO_OUT(0) & 1u << 2 ? "driven high" : "driven low");
    print(", GPIO4 ");
    print(pulls == 1 ? "pulled up\n" : pulls == 2 ? "pulled down\n" : "not pulled\n");
    if (start == 1) {
        pin_write(2, 1);
        pin_output(2);
        pin_pull_up(4);
        sleep_ms(1);
        RTC_OPTIONS |= 1u << 5; /* the first processor, and nothing else */
        for (;;) {}
    }
    if (start == 2) {
        sleep_ms(1);
        restart();
    }
    print("done\n");
    return 0;
}
