# bead: a BEAD_HOME with a space in its path works for install (a Makefile.PL build with
# Bead::HasCompiler), exec and run. perl splits PERL5OPT on whitespace, so bead's runtime
# goes first on PERL5LIB and PERL5OPT holds only -M switches when the path has a space. A ':' in it, which
# PERL5LIB can't hold, is refused by exec with what to do. Without whitespace, PERL5OPT
# keeps -I<runtime> as well, so it works on its own, and PERL5LIB goes without it: the
# runtime is on @INC once.
use strict;
use Test::More;
use Path::Tiny;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();
my $dir = $app->dir;

# a dist with a Makefile.PL (dynamic_config), which records whether Bead::HasCompiler
# answered for ExtUtils::HasCompiler while it ran
my $build = $dir->child('build/Bead-Test-Space-1');
$build->child('lib/Bead/Test')->mkpath;
$build->child('Makefile.PL')->spew(<<'EOF');
use ExtUtils::MakeMaker;
my $hc = ($INC{'ExtUtils/HasCompiler.pm'} || '') =~ m{/Bead/HasCompiler\.pm$} ? 1 : 0;
open my $f, '>', 'lib/Bead/Test/Space.pm' or die $!;
print $f "package Bead::Test::Space;\nour \$VERSION = '1';\nour \$HC = $hc;\n1;\n";
close $f;
WriteMakefile(NAME => 'Bead::Test::Space', VERSION => '1');
EOF
$build->child('lib/Bead/Test/Space.pm')->spew("package Bead::Test::Space;\nour \$VERSION = '1';\n1;\n");
$build->child('META.json')->spew(qq({"name":"Bead-Test-Space","version":"1","meta-spec":{"version":2},"dynamic_config":1,"provides":{"Bead::Test::Space":{"file":"lib/Bead/Test/Space.pm","version":"1"}}}\n));
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Bead-Test-Space-1.tar.gz'), "Bead-Test-Space-1") == 0 or die;

$app->write_cpanfile("requires 'Bead::Test::Space', url => 'file:Bead-Test-Space-1.tar.gz';\nrequires 'Try::Tiny';\n");
$app->write_file("app.pl", 'use Bead::Test::Space; use Try::Tiny; print $INC{"Bead/Isolate.pm"} ? "isolated\n" : "not\n";' . "\n");

my $home = $dir->child('state with space/bead home');
$home->mkpath;
# the harness sets BEAD_HOME for each command: env sets this one after it
my @env = ("env", "BEAD_HOME=$home");

$app->cmd(@env, $bead, "install");
is $app->exit_code, 0, "install" or diag $app->stderr;
unlike $app->stderr, qr/Illegal switch/;

my $hc = sub {
    $app->cmd(@env, $bead, "exec", "--", "perl", "-MBead::Test::Space", "-e", 'print "$Bead::Test::Space::HC\n"');
    is $app->exit_code, 0, "exec" or diag $app->stderr;
    chomp(my $v = $app->stdout);
    $v;
};
if ($hc->() ne '1') {
    # the compiler probe runs in the background the first time: build again with its answer,
    # once it has one (a slow probe, on a busy machine, can outlast the first install)
    for (1 .. 300) {
        last if grep { $_->basename =~ /^cc-probe-[0-9a-f]+$/ } (-d "$home/cache" ? $home->child('cache')->children : ());
        select undef, undef, undef, 0.1;
    }
    $home->child('builds')->remove_tree({ safe => 0 });
    $app->cmd(@env, $bead, "install");
    is $app->exit_code, 0, "install again" or diag $app->stderr;
}
my $cc = `$^X -MExtUtils::CBuilder -e "print ExtUtils::CBuilder->new(quiet => 1)->have_compiler ? 1 : 0" 2>/dev/null`;
SKIP: {
    skip "this perl can't build XS: no Bead::HasCompiler", 1 unless $cc eq '1';
    is $hc->(), '1', "Makefile.PL ran with Bead::HasCompiler";
}

$app->cmd(@env, $bead, "exec", "--", "perl", "-MTry::Tiny", "-e", 'print grep(/site_perl/, @INC) ? "site\n" : "isolated\n"; print "$ENV{PERL5OPT}\n"');
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\n-MBead::Isolate\n", "exec: site_perl is off \@INC, PERL5OPT has no path";

# a shell command, so perl gets only the environment (no -I on its command line)
$app->cmd(@env, $bead, "exec", "--", "sh", "-c", q{perl -MTry::Tiny -e 'print $INC{"Bead/Isolate.pm"} ? "isolated\n" : "not\n"'});
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\n", "exec sh -c perl";

$app->cmd(@env, $bead, "run", "app.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\n", "run app.pl";

# under taint perl ignores PERL5LIB and PERL5OPT: the runtime and libs come as -I
$app->cmd(@env, $bead, "exec", "--", "perl", "-T", "-MTry::Tiny", "-e", 'print $INC{"Bead/Isolate.pm"} ? "isolated\n" : "not\n"');
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\n", "exec perl -T";

# the harness's BEAD_HOME has no whitespace: PERL5OPT carries -I<runtime> too, so a perl
# started with PERL5LIB cleared still loads Bead::Isolate (the project's modules are gone)
$app->cmd($bead, "install");
is $app->exit_code, 0, "install, BEAD_HOME without a space" or diag $app->stderr;
$app->cmd($bead, "exec", "--", "sh", "-c", q{env -u PERL5LIB perl -e 'print $INC{"Bead/Isolate.pm"} ? "isolated\n" : "not\n"; print grep(/site_perl/, @INC) ? "site\n" : "nosite\n"'});
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\nnosite\n", "PERL5LIB cleared: PERL5OPT alone loads Bead::Isolate";
$app->cmd($bead, "exec", "--", "perl", "-e", 'print "$ENV{PERL5OPT}\n"');
like $app->stdout, qr/^-I\S+ -MBead::Isolate$/, "PERL5OPT has -I<runtime>";

# the runtime is on @INC once, wherever it comes from
my $runtimes = q{print scalar(grep m{/runtime/}, @INC), "\n"};
$app->cmd($bead, "exec", "--", "perl", "-e", $runtimes);
is $app->stdout, "1\n", "exec perl: the runtime once on \@INC";
$app->cmd($bead, "exec", "--", "perl", "-T", "-e", $runtimes);
is $app->stdout, "1\n", "exec perl -T: once";
$app->cmd($bead, "exec", "--", "sh", "-c", "perl -e '$runtimes'");
is $app->stdout, "1\n", "a perl the command starts: once";

# a ':' can't be on PERL5LIB
my $colon = $dir->child('state:colon');
$colon->mkpath;
$app->cmd("env", "BEAD_HOME=$colon", $bead, "exec", "--", "perl", "-e1");
isnt $app->exit_code, 0, "exec refuses a BEAD_HOME with ':'";
like $app->stderr, qr/has a ':' in its path.*\n.*Set BEAD_HOME to a directory without one/;

done_testing;
