# bead cpanm: build.log reads as cpanm-reporter (App::cpanminus::reporter) reads cpanm's.
# Each dist's lines are one block, written when it's done, even when dists build in
# parallel; `Entering Foo-1.0` names the dist's directory in the work directory, and
# latest-build/Foo-1.0/ has its MYMETA.json. Then the real cpanm-reporter, when the test
# deps have it (tests/bin/setup-deps), reads the log: one report per tested dist, with its
# name, version and grade, written to files (never sent), and none for a run that tested
# nothing. bead's first line isn't cpanm's, so the reporter's header check is patched here
# to take it, as the reporter would have to be taught.
# The front end's alone: the main CLI's build.log isn't written in blocks, and has no
# latest-build/; its half of this (what fails, what's tested, the log's header, fetches and
# test output) is lib_install_tested_dists.t.
use strict;
use Test::More;
# bead cpanm is an alias of bead lib install now; the cpanm-reporter build.log goes with the
# front end's code
plan skip_all => "the cpanm front end's build.log, which the cpanm alias no longer writes";
use File::Basename ();
use File::Temp ();
use Bead::Test;
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $home = Bead::Test::tempdir();
local $ENV{BEAD_HOME} = "$home/bead";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};
# bead cpanm builds with the perl on PATH: this one, which runs the reporter too (it
# skips a log from another perl)
local $ENV{PATH} = File::Basename::dirname($^X) . ":$ENV{PATH}";

# a darkpan with a dist needing two others, whose tests print as they go, and a dist
# whose tests fail
my $pan = "$home/pan";
my $authors = "$pan/authors/id/B/BE/BEADTEST";
system("mkdir", "-p", $authors, "$pan/modules", "$home/src") == 0 or die;
my @index;
sub dist {
    my ($name, $requires, $test) = @_;
    (my $module = $name) =~ s/-/::/g;
    my $dir = "$home/src/$name-1.0";
    mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Bead"; mkdir "$dir/t";
    (my $file = $name) =~ s/^Bead-//;
    open my $pm, ">", "$dir/lib/Bead/$file.pm" or die; print $pm "package $module;\nour \$VERSION = '1.0';\n1;\n"; close $pm;
    my $req = join ", ", map { "'$_' => 0" } @$requires;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '1.0', PREREQ_PM => { $req });\n";
    close $mf;
    open my $t, ">", "$dir/t/basic.t" or die; print $t $test; close $t;
    system("tar", "czf", "$authors/$name-1.0.tar.gz", "-C", "$home/src", "$name-1.0") == 0 or die;
    push @index, sprintf("%-40s %s  %s\n", $module, "1.0", "B/BE/BEADTEST/$name-1.0.tar.gz");
}
# a few lines a while apart (on stderr, which the harness passes on), so two dists' tests
# running at once would interleave
my $slow = sub {
    my $tag = shift;
    qq{use Test::More; \$| = 1; for my \$i (1..6) { select undef, undef, undef, 0.15; diag "$tag line \$i"; ok 1 } done_testing;\n};
};
dist("Bead-RepB", [], $slow->("rep-b"));
dist("Bead-RepC", [], $slow->("rep-c"));
dist("Bead-RepA", ["Bead::RepB", "Bead::RepC"], $slow->("rep-a"));
dist("Bead-RepFail", [], qq{use Test::More; \$| = 1; for my \$i (1..6) { select undef, undef, undef, 0.15; diag "rep-fail line \$i"; ok 1 } ok 0, "fails"; done_testing;\n});
my $text = "File: 02packages.details.txt\nLine-Count: " . @index . "\n\n" . join "", sort @index;
gzip \$text => "$pan/modules/02packages.details.txt.gz" or die $GzipError;

my $out = `$bead cpanm -j4 --mirror-only --mirror file://$pan -L $home/lib Bead::RepA Bead::RepFail 2>&1`;
isnt $?, 0, "Bead::RepFail fails its tests" or diag $out;
like $out, qr/^Successfully installed Bead-RepA-1\.0$/m, "the others install" or diag $out;
my $log = do { local $/; open my $fh, '<', "$home/cpanm/build.log" or die "build.log: $!"; <$fh> };

my ($header) = split /\n/, $log;
like $header, qr/^bead \(bead\) \d+\.\d+\.\d+\S* on perl 5\.\d+ built for \S+$/, "bead's own first line";

my @dists = qw(Bead-RepA-1.0 Bead-RepB-1.0 Bead-RepC-1.0 Bead-RepFail-1.0);
for my $d (@dists) {
    like $log, qr/^Entering \Q$d\E$/m, "Entering $d, named as in the work directory";
    ok -f "$home/cpanm/latest-build/$d/MYMETA.json", "latest-build/$d/MYMETA.json";
}
like do { local $/; open my $fh, '<', "$home/cpanm/latest-build/Bead-RepA-1.0/MYMETA.json" or die; <$fh> }, qr/"Bead::RepB"/, "the dist's own MYMETA.json";

# whose line each is: a dist's step lines and its tests' output
my @owners;
for (split /\n/, $log) {
    my $who = /^(?:Entering|Configuring|Building and testing|Successfully installed) (Bead-Rep\w+)-1\.0/ ? $1
            : /^# rep-(\w+) line/ ? "Bead-Rep" . ucfirst($1)
            : next;
    push @owners, $who unless @owners && $owners[-1] eq $who;
}
is_deeply [sort @owners], [sort map { s/-1\.0$//r } @dists], "each dist's lines are one block" or diag explain \@owners;
my %at; @at{@owners} = 0..$#owners;
ok $at{'Bead-RepB'} < $at{'Bead-RepA'} && $at{'Bead-RepC'} < $at{'Bead-RepA'}, "the dependencies' blocks first, as they're done first";
like $log, qr/^Fetching file:\S+\/Bead-RepB-1\.0\.tar\.gz\n(?:.*\n)*?^Entering Bead-RepB-1\.0$/m, "a block has its dist's url";

SKIP: {
    skip "App::cpanminus::reporter isn't in the test deps (tests/bin/setup-deps)", 1
      unless eval { require App::cpanminus::reporter; 1 };

    # reports go into files: the File transport, checked by the wrapper; no proxy reaches
    # anything (127.0.0.1:9 is closed); the history is skipped, so nothing else is written
    my $dir = "$home/reporter";
    mkdir $dir; mkdir "$dir/reports";
    open my $c, ">", "$dir/config.ini" or die; print $c "email_from = Bead Test <bead-test\@example.invalid>\ntransport = File $dir/reports\n"; close $c;
    open my $w, ">", "$dir/run.pl" or die; print $w <<'PERL'; close $w;
use strict;
use warnings;
require App::cpanminus::reporter;
my $file = $INC{'App/cpanminus/reporter.pm'};
my $src = do { local $/; open my $fh, '<', $file or die "$file: $!"; <$fh> };
my $old = q{$header =~ /^cpanm \(App::cpanminus\) (\d+\.\d+) on perl (\d+\.\d+)/};
my $new = q{$header =~ /^(?:cpanm \(App::cpanminus\)|bead \(bead\)) (\d+\.\d+(?:\.\d+)?)\S* on perl (\d+\.\d+)/};
$src =~ s/\Q$old\E/$new/ or die "App::cpanminus::reporter's header check isn't the one this patches\n";
{
    local $SIG{__WARN__} = sub { warn @_ unless $_[0] =~ /redefined/ };
    eval "no warnings 'redefine';\n#line 1 \"$file\"\n$src" or die $@;
}
my $r = App::cpanminus::reporter->new(build_dir => $ENV{PERL_CPANM_HOME}, 'skip-history' => 1);
$r->_check_cpantesters_config_data or die "no CPAN Testers config\n";
die "the CPAN Testers config's transport isn't File\n" unless ($r->config->transport_name // '') eq 'File';
$r->run;
PERL
    local $ENV{PERL_CPAN_REPORTER_DIR} = $dir;
    local $ENV{PERL_CPAN_REPORTER_CONFIG} = "$dir/config.ini";
    local @ENV{qw(http_proxy https_proxy HTTP_PROXY HTTPS_PROXY)} = ("http://127.0.0.1:9") x 4;
    my $reports = sub {
        opendir my $dh, "$dir/reports" or die; my @r = sort grep /\.rpt$/, readdir $dh;
        unlink map "$dir/reports/$_", @r;
        [map { /^(\w+)\.(Bead-Rep\w+-1\.0)\./ ? "$1 $2" : $_ } @r];
    };

    subtest 'cpanm-reporter' => sub {
        my $rout = `$^X $dir/run.pl 2>&1`;
        is $?, 0, "the reporter runs" or diag $rout;
        like $rout, qr{^sending: \(file://\S+/B/BE/BEADTEST/Bead-RepB-1\.0\.tar\.gz, BEADTEST, Bead-RepB-1\.0, PASS\)$}m, "the dist's url, author, name and grade" or diag $rout;
        my @files = do { opendir my $dh, "$dir/reports" or die; grep /\.rpt$/, readdir $dh };
        my ($a_report) = grep /^pass\.Bead-RepA-1\.0\./, @files;
        my $text = $a_report ? do { local $/; open my $fh, '<', "$dir/reports/$a_report" or die; <$fh> } : '';
        like $text, qr/^\s+!?\s*Bead::RepB\s+0\s/m, "its prerequisites, from latest-build's MYMETA.json";
        like $text, qr/# rep-a line 6/, "its test output";
        unlike $text, qr/# rep-[bc] line/, "and no other dist's";
        is_deeply $reports->(), ["fail Bead-RepFail-1.0", "pass Bead-RepA-1.0", "pass Bead-RepB-1.0", "pass Bead-RepC-1.0"], "one report per tested dist" or diag $rout;

        # nothing tested: no reports
        my $again = `$bead cpanm -j4 --mirror-only --mirror file://$pan -L $home/lib Bead::RepA 2>&1`;
        is $?, 0, "up to date" or diag $again;
        $rout = `$^X $dir/run.pl 2>&1`;
        is $?, 0 or diag $rout;
        is_deeply $reports->(), [], "no report for a dist that wasn't tested" or diag $rout;

        # tested again: reported again (the dists' directories are this run's)
        $again = `$bead cpanm -j4 --reinstall --mirror-only --mirror file://$pan -L $home/lib Bead::RepB 2>&1`;
        is $?, 0, "reinstalled" or diag $again;
        $rout = `$^X $dir/run.pl 2>&1`;
        is_deeply $reports->(), ["pass Bead-RepB-1.0"], "the dist tested" or diag $rout;
    };
}

done_testing;
