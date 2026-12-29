/* An ESP32 with ESP-IDF under the program: FreeRTOS on both processors, and
   ESP-IDF's own drivers for the pins, the flash and the serial port.

     GPIO2   an LED, through a resistor, to ground. A task on the second
             processor turns it over every quarter of a second.
     GPIO4   a button to ground; the pin's own pull-up holds it high
             otherwise. The falling edge is an interrupt, which hands over
             to a task through a queue; the task counts the presses and
             prints each.
     UART0   the console, at 115200 baud. The program says what it runs on
             and how many times it has started, which it keeps in flash,
             and gives back what is typed, a line at a time.

   Both pins are among the six that the chip reads once as it comes out of
   reset, to know how to start. An LED to ground and a button to ground
   leave them low then, which is where the chip's own pull-downs hold them
   with nothing connected: it starts the same, button held or not. */
#include <inttypes.h>
#include <stdio.h>
#include <string.h>

#include "driver/gpio.h"
#include "driver/uart.h"
#include "driver/uart_vfs.h"
#include "esp_attr.h"
#include "esp_chip_info.h"
#include "esp_err.h"
#include "esp_flash.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "nvs.h"
#include "nvs_flash.h"

#define LED GPIO_NUM_2
#define BUTTON GPIO_NUM_4
#define CONSOLE UART_NUM_0

/* How long the contacts of a button are given to come to rest. */
#define SETTLE_MS 30

/* The falling edges of the button, from its interrupt to its task. */
static QueueHandle_t edges;

/* How many times the program has started, this time included. The count
   is one of the named values that ESP-IDF keeps in a part of the flash
   (NVS), so it is still there after the EN button, and after the power
   has been off. */
static uint32_t count_the_start(void) {
    nvs_handle_t kept;
    uint32_t starts = 0;

    /* A flash that other firmware has filled its own way is wiped first. */
    esp_err_t found = nvs_flash_init();
    if (found == ESP_ERR_NVS_NO_FREE_PAGES || found == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_ERROR_CHECK(nvs_flash_erase());
        found = nvs_flash_init();
    }
    ESP_ERROR_CHECK(found);
    ESP_ERROR_CHECK(nvs_open("esp32_idf", NVS_READWRITE, &kept));
    nvs_get_u32(kept, "starts", &starts); /* not there the first time: 0 stays */
    starts++;
    ESP_ERROR_CHECK(nvs_set_u32(kept, "starts", starts));
    ESP_ERROR_CHECK(nvs_commit(kept));
    nvs_close(kept);
    return starts;
}

/* The button's interrupt. It only says that there was an edge: what to
   make of it is the task's business, which may take its time. */
static void IRAM_ATTR on_edge(void *arg) {
    BaseType_t woken = pdFALSE;
    uint8_t edge = 1;

    xQueueSendFromISR(edges, &edge, &woken);
    if (woken) portYIELD_FROM_ISR();
}

/* Counts the presses. The contacts of a real button bounce for a few
   milliseconds as they close and again as they open, and every bounce is
   a falling edge. So after an edge the task waits until they are at rest,
   forgets the edges that came meanwhile, and counts a press if the button
   is down then. */
static void count_presses(void *arg) {
    unsigned presses = 0;
    uint8_t edge;

    for (;;) {
        xQueueReceive(edges, &edge, portMAX_DELAY);
        vTaskDelay(pdMS_TO_TICKS(SETTLE_MS));
        xQueueReset(edges);
        if (gpio_get_level(BUTTON) == 0) printf("press %u\n", ++presses);
    }
}

/* Gives back what is typed, a line at a time. A line ends where Enter was
   pressed: a terminal sends a carriage return for that, and the console
   hands it on as the end of a line. */
static void echo(void *arg) {
    static char line[128];

    for (;;) {
        if (!fgets(line, sizeof line, stdin)) {
            vTaskDelay(1);
            continue;
        }
        line[strcspn(line, "\n")] = 0;
        if (line[0]) printf("echo: %s\n", line);
    }
}

/* The second processor's task: turns the LED over every quarter of a
   second, the first time a quarter of a second after it starts. The
   moments are counted on from the start in ticks of FreeRTOS's clock, not
   from whenever the last turn was done with, so the blink keeps time. */
static void blink(void *arg) {
    TickType_t next = xTaskGetTickCount();

    printf("idf: processor %d blinks the LED on GPIO%d\n", (int)xPortGetCoreID(), LED);
    for (int lit = 1;; lit = !lit) {
        xTaskDelayUntil(&next, pdMS_TO_TICKS(250));
        gpio_set_level(LED, lit);
    }
}

void app_main(void) {
    esp_chip_info_t chip;
    uint32_t flash = 0;

    esp_chip_info(&chip);
    esp_flash_get_size(NULL, &flash);
    printf("idf: an ESP32 with %d processors, revision v%d.%d, %" PRIu32 " MB of flash\n", chip.cores,
           chip.revision / 100, chip.revision % 100, flash >> 20);
    printf("idf: start %" PRIu32 "\n", count_the_start());

    gpio_config_t led = {.pin_bit_mask = 1ULL << LED, .mode = GPIO_MODE_OUTPUT};
    gpio_config_t button = {
        .pin_bit_mask = 1ULL << BUTTON,
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_ENABLE,
        .intr_type = GPIO_INTR_NEGEDGE,
    };
    ESP_ERROR_CHECK(gpio_config(&led));
    ESP_ERROR_CHECK(gpio_config(&button));
    edges = xQueueCreate(8, sizeof(uint8_t));
    ESP_ERROR_CHECK(gpio_install_isr_service(0));
    ESP_ERROR_CHECK(gpio_isr_handler_add(BUTTON, on_edge, NULL));

    /* Reading takes ESP-IDF's driver for the serial port: without it a
       read does not wait for what is typed. */
    ESP_ERROR_CHECK(uart_driver_install(CONSOLE, 256, 0, 0, NULL, 0));
    uart_vfs_dev_use_driver(CONSOLE);
    printf("idf: button to ground on GPIO%d; type a line and press Enter, and it comes back\n", BUTTON);

    /* The task that blinks is made last, and says so itself: when its
       line is there, everything is set up. */
    xTaskCreatePinnedToCore(count_presses, "presses", 4096, NULL, 5, NULL, 0);
    xTaskCreatePinnedToCore(echo, "echo", 4096, NULL, 5, NULL, 0);
    xTaskCreatePinnedToCore(blink, "blink", 4096, NULL, 5, NULL, 1);
}
