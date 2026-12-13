const deps: Label[] = ["//lib:greeting"];
cc_binary({ name: "hello", srcs: ["hello.cpp"], deps });
cc_test({ name: "greeting_test", srcs: ["test.cpp"], deps });
