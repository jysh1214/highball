# The parts of ESP-IDF that main.c calls by name: the pins, the serial
# port and the reading of it as a file, what the chip is, the named values
# kept in flash, and the flash.
idf_component_register(
    SRCS "main.c"
    PRIV_REQUIRES esp_driver_gpio esp_driver_uart esp_hw_support nvs_flash spi_flash vfs
)
