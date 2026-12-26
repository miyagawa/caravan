# bead: `bead cpm install` prints what cpm 1.1.7 prints, all on stderr: a DONE line per dist
# built or tested (or reused: tests/cpm/t/30_prebuilt.t), a FAIL line per failure with its phase, "N distributions
# installed.", and after a failure where build.log is (or the log itself with
# --show-build-log-on-failure); -v adds every step with the process id and its time;
# --progress tty draws the worker lines and prints a DONE install line per dist
use strict;
use Test::More;
use File::Temp ();
use Cwd ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, %file) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-$version";
    system("mkdir", "-p", "$dir/lib/" . ($path =~ m{(.*)/} ? $1 : ""), "$dir/t") == 0 or die;
    my %all = (
        "lib/$path.pm" => "package $module; our \$VERSION = '$version'; 1;\n",
        "Makefile.PL" => "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n",
        "t/ok.t" => "use Test::More tests => 1; ok 1;\n",
        %file,
    );
    for my $f (keys %all) {
        open my $fh, ">", "$dir/$f" or die "$dir/$f: $!";
        print $fh $all{$f};
    }
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $good   = dist("Bead-CpmGood", "0.01");
my $other  = dist("Bead-CpmOther", "0.02");
my $broken = dist("Bead-CpmBroken", "0.01", "Makefile.PL" => "die 'this dist does not configure';\n");
my $flunks = dist("Bead-CpmFlunks", "0.01", "t/ok.t" => "use Test::More tests => 1; ok 0, 'this test fails';\n");

sub cpm {
    my ($app, @args) = @_;
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, @args);
    $lib;
}

# cpm names a dist given as a path by its URI
my ($G, $O, $B, $F) = map "file://$_", $good, $other, $broken, $flunks;

my $cpanm_lines = qr/^(?:--> Working on|Fetching |Configuring |Building |Successfully |---> )/m;

subtest 'piped: a DONE line per dist and the count, on stderr' => sub {
    my $app = cli(clean => 1);
    my $lib = cpm($app, $good, $other);
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "", "nothing on stdout";
    my @lines = split /\n/, $app->stderr;
    is_deeply [ sort grep /^DONE/, @lines ], [ "DONE build $G", "DONE build $O" ], "DONE build per dist" or diag $app->stderr;
    is_deeply [ grep !/^DONE/, @lines ], [ "Installing distributions...", "2 distributions installed." ], "then the install and the count";
    unlike $app->stderr, $cpanm_lines, "none of cpanm's lines";
    ok -f "$lib/lib/perl5/Bead/CpmGood.pm", "installed";

    cpm($app, "--test", $other, "--reinstall");
    like $app->stderr, qr/^DONE test \Q$O\E$/m, "--test: DONE test";
};

subtest 'a failure, without and with --show-build-log-on-failure' => sub {
    my $app = cli(clean => 1);
    my $home = $app->dir->child(".state/bead-home");
    cpm($app, $broken, $good);
    isnt $app->exit_code, 0;
    is $app->stdout, "", "nothing on stdout";
    my $err = $app->stderr;
    like $err, qr/\AFAIL configure \Q$B\E\n/, "the FAIL line with its phase, when it fails";
    like $err, qr/^DONE build \Q$G\E$/m, "the other dist is built";
    like $err, qr/^Installing distributions...\nFAIL install \Q$B\E\n1 distribution installed\.\n/m, "the failure again at the end, then the count";
    like $err, qr/^See \Q$home\E\/build\.log for details\.\nYou may want to execute cpm with --show-build-log-on-failure,\nso that the build\.log is automatically dumped on failure\.\n\z/m, "and where the log is";
    unlike $err, qr/this dist does not configure/, "not the log itself";
    unlike $err, $cpanm_lines, "none of cpanm's lines";

    cpm($app, "--show-build-log-on-failure", $broken);
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^FAIL install \Q$B\E\n0 distribution installed\.\n/m, "cpm's count, singular for 0";
    like $app->stderr, qr/this dist does not configure/, "--show-build-log-on-failure: the log";
    unlike $app->stderr, qr/^See .*build\.log/m, "instead of where it is";

    cpm($app, "--test", $flunks);
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^FAIL test \Q$F\E$/m, "a test failure is in the test phase";

    cpm($app, "Bead::NoSuchModule");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/\AFAIL resolve Bead::NoSuchModule\n/, "a module that doesn't resolve";
    like $app->stderr, qr/^FAIL resolve Bead::NoSuchModule\n0 distribution installed\.$/m, "and at the end";
};

subtest '-v: every step, with the process id and its time' => sub {
    my $app = cli(clean => 1);
    cpm($app, "-v", $good);
    is $app->exit_code, 0 or diag $app->stderr;
    my $err = $app->stderr;
    like $err, qr/^\d+ DONE fetch     \(\d+\.\d{3}sec\) \Q$G\E$/m, "fetch";
    like $err, qr/^\d+ DONE configure \(\d+\.\d{3}sec\) \Q$G\E$/m, "configure";
    like $err, qr/^\d+ DONE build     \(\d+\.\d{3}sec\) \Q$G\E$/m, "build";
    like $err, qr/^\d+ DONE install   \Q$G\E\n1 distribution installed\.\n\z/m, "install, then the count";
    unlike $err, qr/^Installing distributions/m, "not the plain mode's line";
    unlike $err, qr/Running Makefile\.PL|Writing Makefile/, "not the build's own output";
    is $app->stdout, "", "nothing on stdout";
};

subtest '--progress tty: worker lines, then DONE install per dist' => sub {
    my $app = cli(clean => 1);
    cpm($app, "--progress", "tty", "-w", "2", $good);
    is $app->exit_code, 0 or diag $app->stderr;
    my $err = $app->stderr;
    unlike $err, qr/^DONE build/m, "no DONE build while the progress is up";
    # after the progress's clearing escapes, when it was drawn (every 250ms)
    like $err, qr/(?:^|\e\[K)DONE install \Q$G\E\n1 distribution installed\.\n\z/m, "DONE install, then the count";
    like $err, qr/^--- \d+\/\d+ ---$/m, "the progress's count" if $err =~ /^---/m;
};

subtest '--color: cpm colours' => sub {
    my $app = cli(clean => 1);
    cpm($app, "--color", $good);
    like $app->stderr, qr/^\e\[32mDONE\e\[m \e\[36mbuild\e\[m \Q$G\E$/m, "DONE green, the phase cyan";
};

subtest "a cpanfile url: named by the url, not the module (PER-195)" => sub {
    my $app = cli(clean => 1);
    system("cp", $other, $app->dir->child("Bead-CpmOther-0.02.tar.gz")) == 0 or die;
    $app->write_cpanfile(<<"EOF");
requires 'Bead::CpmGood', url => '$G';
requires 'Bead::CpmOther', url => 'file:Bead-CpmOther-0.02.tar.gz';
EOF
    cpm($app);
    is $app->exit_code, 0 or diag $app->stderr;
    my @done = sort grep /^DONE/, split /\n/, $app->stderr;
    my $here = Cwd::realpath($app->dir->stringify);
    is_deeply \@done, [ sort "DONE build $G", "DONE build file://$here/Bead-CpmOther-0.02.tar.gz" ],
        "each by its url, a relative file: one made absolute (cpm takes only file://)" or diag $app->stderr;
    unlike $app->stderr, qr{file://Bead::}, "not a URI made of the module";
};

done_testing;
