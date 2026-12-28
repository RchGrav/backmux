# Test only. Run after building backmux-test with the same options.
# make -f Makefile -f experiments/fluitty/live.mk live-check ENGINE=/absolute/target/debug OUT=/absolute/newdir
demo := experiments/fluitty
.PHONY: live-check
live-check: $(TEST_OBJS) $(APP_LIB) $(TH_LIB)
	@test -n "$(ENGINE)" && test -n "$(OUT)" && mkdir "$(OUT)"
	rustc --edition 2021 --crate-type cdylib -C panic=abort -O $(demo)/live.rs \
	    --extern fluitty_scene_api=$(ENGINE)/libfluitty_scene_api.rlib \
	    --extern fluitty_host_adapter=$(ENGINE)/libfluitty_host_adapter.rlib \
	    -L dependency=$(ENGINE)/deps -o $(OUT)/libdemo.so
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) -c $(demo)/live.c -o $(OUT)/live.o
	$(CC) $(ALL_CPPFLAGS) $(TEST_CPPFLAGS) $(CFLAGS) -Dcomp_flush=demo_flush -c src/console/mux_draw.c -o $(OUT)/draw.o
	$(CC) $(CFLAGS) $(LDFLAGS) $(TEST_LDFLAGS) -o $(OUT)/mux-demo $(OUT)/live.o $(OUT)/draw.o \
	    $(filter-out $(TEST_OBJ)/console/compose.o $(TEST_OBJ)/console/mux_draw.o,$(TEST_OBJS)) \
	    $(APP_LIB) $(TH_LIBS) -L$(OUT) -Wl,-rpath,'$$ORIGIN' -ldemo
