// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

// A closed-loop HTTP/1.1 policy reader. All credentials arrive on stdin.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"sort"
	"sync"
	"time"
)

type config struct {
	URL, Method, Body string
	Headers           map[string]string
	Workers, Requests int
	Status, BodyBytes int
}

type sample struct {
	us      float64
	problem string
}

func main() {
	var c config
	if err := json.NewDecoder(os.Stdin).Decode(&c); err != nil || c.Workers < 1 || c.Requests < c.Workers {
		fmt.Fprintln(os.Stderr, "invalid load configuration")
		os.Exit(2)
	}
	transport := &http.Transport{MaxIdleConnsPerHost: c.Workers, MaxConnsPerHost: c.Workers, DisableCompression: true}
	defer transport.CloseIdleConnections()
	client := &http.Client{Transport: transport, Timeout: 2 * time.Second}
	out := make([]sample, c.Requests)
	var ready, done sync.WaitGroup
	ready.Add(c.Workers)
	done.Add(c.Workers)
	begin := make(chan struct{})
	for w := 0; w < c.Workers; w++ {
		go func(w int) {
			defer done.Done()
			ready.Done()
			<-begin
			for i := w; i < c.Requests; i += c.Workers {
				req, err := http.NewRequest(c.Method, c.URL, bytes.NewBufferString(c.Body))
				if err != nil {
					panic(err)
				}
				for k, v := range c.Headers {
					req.Header.Set(k, v)
				}
				t := time.Now()
				resp, err := client.Do(req)
				var transportError net.Error
				if err == nil {
					n, readErr := io.Copy(io.Discard, resp.Body)
					resp.Body.Close()
					switch {
					case readErr != nil:
						out[i].problem = "body read error"
					case resp.StatusCode != c.Status:
						out[i].problem = resp.Status
					case n != int64(c.BodyBytes):
						out[i].problem = "wrong body length"
					}
				} else if errors.As(err, &transportError) && transportError.Timeout() {
					out[i].problem = "timeout"
				} else {
					out[i].problem = "connection error"
				}
				out[i].us = float64(time.Since(t).Nanoseconds()) / 1000
			}
		}(w)
	}
	ready.Wait()
	t := time.Now()
	close(begin)
	done.Wait()
	seconds := time.Since(t).Seconds()
	latency := make([]float64, 0, c.Requests)
	failures := make(map[string]int)
	for _, s := range out {
		if s.problem != "" {
			failures[s.problem]++
		} else {
			latency = append(latency, s.us)
		}
	}
	sort.Float64s(latency)
	err := json.NewEncoder(os.Stdout).Encode(map[string]any{
		"error_kinds": failures, "success_us": latency, "errors": c.Requests - len(latency), "seconds": seconds,
	})
	if err != nil {
		panic(err)
	}
}
