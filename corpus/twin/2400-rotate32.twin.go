package main

import (
	"fmt"
	"math/bits"
)

func main() {
	state := uint64(12345)
	hash := uint64(0xcbf29ce484222325)
	for step := 0; step < 1000000; step++ {
		state = state*6364136223846793005 + 1442695040888963407
		count := int(state>>40) & 31
		hash = (hash ^ uint64(bits.RotateLeft32(uint32(state), -count))) * 0x100000001b3
		hash = (hash ^ uint64(bits.RotateLeft32(uint32(state), count))) * 0x100000001b3
	}
	fmt.Println(int64(hash))
	for count := 0; count < 32; count++ {
		fmt.Println(bits.RotateLeft32(0x80000001, -count))
		fmt.Println(bits.RotateLeft32(0xfffffffe, count))
	}
}
