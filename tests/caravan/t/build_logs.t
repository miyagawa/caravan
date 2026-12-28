# caravan: each run's logs in its work directory: build.log with the run's header and timeline,
# and a log for each dist it builds with that dist's output and nothing of another's, built
# at once with -j. No ~/.caravan/build.log or latest-build link to the last run. CARAVAN_LOG_DIR
# puts a run's logs in a directory of its own there instead.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Path::Tiny ();

my $dist = sub {
    my($app, $name, $makefile_pl) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $file = "$name.pm") =~ s{-}{/}g;
    $app->path("$name/lib/$file")->spew("package $module;\nour \$VERSION = '0.01';\n1;\n");
    $app->path("$name/Makefile.PL")->spew($makefile_pl // "print qq{${name}-configure-marker\\n};\nuse ExtUtils::MakeMaker;\nWriteMakefile(NAME => '$module', VERSION => '0.01');\n");
    "./$name";
};

# the run's directory under $dir: the one with a build.log
my $runs = sub {
    my $dir = shift;
    [ grep { -f "$_/build.log" } map { "$_" } Path::Tiny::path($dir)->children ];
};

subtest 'a log for each dist, beside the run\'s build.log' => sub {
    my $app = cli(own_home => 1);
    my @dists = map { $dist->($app, $_) } qw(Caravan-LogA Caravan-LogB);
    $app->run_ok("lib", "install", "-j", "2", "-L", "lib", @dists);
    my $home = $app->{home};
    ok !-e $home->child("build.log") && !-l $home->child("build.log"), "no build.log link in CARAVAN_HOME";
    ok !-e $home->child("latest-build") && !-l $home->child("latest-build"), "no latest-build link";
    my $runs = $runs->($home->child("work"));
    is @$runs, 1, "one run's directory" or diag explain $runs;
    my $run = Path::Tiny::path($runs->[0]);
    my $build = $run->child("build.log")->slurp;
    like $build, qr/^Command line: /m, "build.log has the run's header";
    like $build, qr/^Configuring \S*Caravan-LogA\b/m, "and its timeline";
    for my $pair ([qw(Caravan-LogA Caravan-LogB)], [qw(Caravan-LogB Caravan-LogA)]) {
        my($me, $other) = @$pair;
        my($log) = grep { /\Q$me\E[^\/]*\.log$/ } map { "$_" } $run->children;
        ok $log, "$me has a log of its own" or diag explain [ $run->children ];
        next unless $log;
        my $text = Path::Tiny::path($log)->slurp;
        like $text, qr/^$me-configure-marker$/m, "with its configure output";
        like $text, qr/^Building \Q$me\E/m, "its build";
        unlike $text, qr/\Q$other\E/, "and nothing of $other's";
    }
    unlike $build, qr/configure-marker/, "build.log has no command's output";
};

subtest 'one log for each source: two directories of one name, and a dist named Build' => sub {
    my $app = cli(own_home => 1);
    # the same name in two places, each printing its own marker
    for my $where (qw(a b)) {
        $app->path("$where/Caravan-LogSame/lib/Caravan/LogSame$where.pm")->spew("package Caravan::LogSame$where;\nour \$VERSION = '0.01';\n1;\n");
        $app->path("$where/Caravan-LogSame/Makefile.PL")->spew("print qq{same-$where-marker\\n};\nuse ExtUtils::MakeMaker;\nWriteMakefile(NAME => 'Caravan::LogSame$where', VERSION => '0.01');\n");
    }
    my $build = $dist->($app, "Build");
    $app->run_ok("lib", "install", "-j", "3", "-L", "lib", "./a/Caravan-LogSame", "./b/Caravan-LogSame", $build);
    my $run = $app->run_dir;
    my %logs = map { $_->basename => scalar $_->slurp } grep { /\.log$/ } $run->children;
    like $logs{"build.log"}, qr/^Command line: /m, "build.log is the run's";
    my @same = grep { /^Caravan-LogSame(?:-\d+)?\.log$/ } keys %logs;
    is @same, 2, "a log for each Caravan-LogSame" or diag explain [ sort keys %logs ];
    for my $where (qw(a b)) {
        my @with = grep { $logs{$_} =~ /^same-$where-marker$/m } @same;
        is @with, 1, "$where\'s output in one of them";
    }
    ok +(grep { $logs{$_} =~ /^Build-configure-marker$/m && $_ ne "build.log" } keys %logs), "Build's log isn't build.log"
        or diag explain [ sort keys %logs ];
    unlike $logs{"build.log"}, qr/configure-marker/, "nor written into it";
};

subtest 'a failure names its dist\'s log' => sub {
    my $app = cli(own_home => 1);
    my $broken = $dist->($app, "Caravan-LogBroken", "die 'caravan_build_logs_marker';\n");
    $app->run_fails("lib", "install", "-L", "lib", "--show-logs", $broken);
    my($log) = $app->stderr =~ m{See (.+[/\\]Caravan-LogBroken\.log) for details};
    ok $log, "the message names the dist's own log" or diag $app->stderr;
    like $app->stderr, qr{^  build log: \Q$log\E$}m, "and so does the tail";
    like Path::Tiny::path($log)->slurp, qr/caravan_build_logs_marker/, "which has the output" if $log;
};

subtest 'CARAVAN_LOG_DIR' => sub {
    my $app = cli(own_home => 1);
    my $logs = Path::Tiny->tempdir;
    my @dists = map { $dist->($app, $_) } qw(Caravan-LogA Caravan-LogB);
    {
        local $ENV{CARAVAN_LOG_DIR} = "$logs";
        $app->run_ok("lib", "install", "-L", "lib", @dists);
        $app->run_ok("lib", "install", "-L", "lib2", "--reinstall", @dists);
    }
    my $runs = $runs->($logs);
    is @$runs, 2, "a directory for each run" or diag explain [ $logs->children ];
    for my $run (map { Path::Tiny::path($_) } @$runs) {
        like $run->child("build.log")->slurp, qr/^Command line: /m, "$run: build.log";
        my @dist_logs = grep { /\.log$/ && !/build\.log$/ } map { "$_" } $run->children;
        is @dist_logs, 2, "$run: and the dists' logs" or diag explain [ $run->children ];
    }
    my @in_work = grep { /\.log$/ } map { "$_" } map { $_->children } grep { $_->is_dir } $app->{home}->child("work")->children;
    is_deeply \@in_work, [], "no logs in the work directories";
};

done_testing;
