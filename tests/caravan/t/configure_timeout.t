# caravan: the configure/build/test timeouts count time without output, not total time (PER-69).
# Builds run side by side, so a Makefile.PL that keeps making progress (IO-Tty compiles a
# few hundred probes) can take longer than cpanm's 60s on a busy machine; one that goes
# silent is still stopped. CARAVAN_CONFIGURE_TIMEOUT sets it for every command, and a
# project's caravan.toml `install.configure-timeout` for the main CLI (Carton #139, PR #299).
# caravan.toml's and caravan lib install's checks are in configure_timeout_main.t, so prove -j
# waits out the two files' timeouts side by side.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;


my $app = cli(clean => 1);
for my $d (["Slow-Steady", 'for (1..12) { print "probe $_\n"; select undef, undef, undef, 0.25 }'], ["Slow-Silent", 'sleep 3'], ["Slow-Hush", 'sleep 3'], ["Slow-Quiet", 'sleep 3']) {
    my ($name, $code) = @$d;
    (my $mod = $name) =~ s/-/::/;
    (my $path = $name) =~ s{-}{/};
    $app->dir->child("$name-0.01/lib/" . ($path =~ s{/[^/]+$}{}r))->mkpath;
    $app->write_file("$name-0.01/lib/$path.pm", "package $mod;\nour \$VERSION = '0.01';\n1;\n");
    $app->write_file("$name-0.01/Makefile.PL", "use ExtUtils::MakeMaker;\n\$| = 1;\n$code;\nWriteMakefile(NAME => '$mod', VERSION => '0.01');\n");
}

{
    local $ENV{CARAVAN_CONFIGURE_TIMEOUT} = 2;
    $app->run("lib", "install", "-L", "lib", "./Slow-Steady-0.01");
    is $app->exit_code, 0, "a configure printing every quarter second runs past a 2s timeout" or diag $app->stderr;

    $app->run("lib", "install", "-L", "lib", "./Slow-Silent-0.01");
    isnt $app->exit_code, 0, "a silent configure is stopped";
    like $app->stderr . $app->stdout, qr/Timed out \(no output for 2s\)/, "CARAVAN_CONFIGURE_TIMEOUT sets it";
    like $app->stderr . $app->stdout, qr/Configure failed for .*Slow-Silent/;
    local $ENV{CARAVAN_CONFIGURE_TIMEOUT} = "2m";
    $app->run("lib", "install", "-L", "lib", "./Slow-Silent-0.01");
    isnt $app->exit_code, 0, "a bad CARAVAN_CONFIGURE_TIMEOUT is an error";
    like $app->stderr, qr/CARAVAN_CONFIGURE_TIMEOUT must be a number of seconds/;
}

# the cpanm alias doesn't take --configure-timeout: the message names the setting
$app->run("cpanm", "--configure-timeout", 2, "-L", "lib", "./Slow-Steady-0.01");
is $app->exit_code, 2;
like $app->stderr, qr/^caravan cpanm: --configure-timeout isn't supported\. Use `CARAVAN_CONFIGURE_TIMEOUT`/m;

done_testing;
