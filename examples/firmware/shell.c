/* A computer to talk to: a few commands, typed at the console, work the
   pins.

     on 3      drive GP3 high          read 3    what GP3 reads
     off 3     drive GP3 low           pins      what all sixteen read
     in 3      let GP3 go: an input,   help      this list
               with its pull-up on

   What is typed arrives on the serial port. The program echoes it, as a
   terminal expects, and sleeps between one character and the next: the
   serial port's interrupt wakes it. */
#include "board.h"

static void say(const char *text, unsigned pin, const char *rest) {
    print(text);
    print_number(pin);
    print(rest);
}

/* Is `line` the word `name`, alone or followed by a space? If so, step
   over it and the spaces after it. */
static int word(const char **line, const char *name) {
    const char *at = *line;
    for (; *name; name++, at++)
        if (*at != *name) return 0;
    if (*at && *at != ' ') return 0;
    while (*at == ' ') at++;
    *line = at;
    return 1;
}

/* The pin number at the start of `line`: 0 to 15, or -1 if it is not one. */
static int pin_number(const char *line) {
    int pin = 0;
    if (!*line) return -1;
    for (; *line; line++) {
        if (*line < '0' || *line > '9') return -1;
        pin = pin * 10 + (*line - '0');
        if (pin > 15) return -1;
    }
    return pin;
}

static void drive(int pin, int level) {
    if (level) GPIO_OUTPUT |= GP(pin);
    else GPIO_OUTPUT &= ~GP(pin);
    GPIO_PULLUP &= ~GP(pin);
    GPIO_OUTPUT_EN |= GP(pin);
    say("GP", pin, level ? " drives 1\r\n" : " drives 0\r\n");
}

static void run(const char *line) {
    static const char help[] =
        "on N    drive GPn high        read N   what GPn reads\r\n"
        "off N   drive GPn low         pins     what all sixteen read\r\n"
        "in N    let GPn go: an input, with its pull-up on\r\n";
    while (*line == ' ') line++;
    if (!*line) return;
    if (word(&line, "help")) {
        print(help);
    } else if (word(&line, "pins")) {
        uint32_t levels = GPIO_INPUT;
        print("GP0 to GP15: ");
        for (int pin = 0; pin < 16; pin++) put(levels >> pin & 1 ? '1' : '0');
        print("\r\n");
    } else {
        int what = word(&line, "on") ? 1 : word(&line, "off") ? 2 : word(&line, "in") ? 3 : word(&line, "read") ? 4 : 0;
        int pin = pin_number(line);
        if (!what) {
            print("what? (help lists the commands)\r\n");
        } else if (pin < 0) {
            print("which pin? 0 to 15\r\n");
        } else if (what <= 2) {
            drive(pin, what == 1);
        } else if (what == 3) {
            GPIO_OUTPUT_EN &= ~GP(pin);
            GPIO_PULLUP |= GP(pin);
            say("GP", pin, " is an input\r\n");
        } else {
            say("GP", pin, GPIO_INPUT & GP(pin) ? " reads 1\r\n" : " reads 0\r\n");
        }
    }
}

int main(void) {
    static char line[64];
    unsigned length = 0;

    GPIO_INPUT_EN = 0xffff; /* every pin can be read, whatever else it does */
    listen();
    UART_INTERRUPTS = 1;
    PLIC_PRIORITY(UART_IRQ) = 1;
    PLIC_ENABLE = 1u << UART_IRQ;
    PLIC_THRESHOLD = 0;
    wake_on(WAKE_ON_DEVICES);
    print("shell: type a command and press Enter (help lists them)\r\n> ");

    for (;;) {
        int c;
        while ((c = typed()) >= 0) {
            if (c == '\r' || c == '\n') {
                print("\r\n");
                line[length] = 0;
                run(line);
                length = 0;
                print("> ");
            } else if (c == 0x7f || c == '\b') {
                if (length) {
                    length--;
                    print("\b \b"); /* rub the character out on the terminal too */
                }
            } else if (c >= ' ' && c < 0x7f && length < sizeof line - 1) {
                line[length++] = (char)c;
                put((char)c);
            }
        }
        sleep();
        unsigned irq = PLIC_CLAIM;
        if (irq) PLIC_CLAIM = irq;
    }
}
