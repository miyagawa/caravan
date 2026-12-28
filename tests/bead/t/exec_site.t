# bead: bead exec/run put Bead::Isolate ahead of the command line's own switches when they
# start a perl (PER-145): perl runs PERL5OPT's -M after the command line's, so `perl -MFoo`
# would load Foo from site_perl before site_perl came off @INC. Under taint perl ignores
# PERL5OPT and PERL5LIB, so -T scripts get the isolation and the project's libs as -I.
use strict;
use Test::More;
use JSON::PP;
use Path::Tiny;
use Bead::Test;
use Bead::Test::CLI 'bead';



# stands in for site_perl: a module the cpanfile doesn't declare
my $site = Path::Tiny->tempdir;
$site->child("Undeclared.pm")->spew("package Undeclared; 1;\n");

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run("install");
is $app->exit_code, 0 or diag $app->stderr;

# the install hides the perl's site dirs; hide the stand-in too
my $env = $app->dir->child(".bead/env.json");
my $j = decode_json($env->slurp_raw);
push @{$j->{hide_inc}}, "$site";
$env->spew_raw(encode_json($j));

# -I puts the stand-in on @INC as perl puts site_perl there: before any -M runs
my @site = ("-I$site");
my $probe = 'print eval { require Undeclared; 1 } ? "leak\n" : "isolated\n"; print eval { require Try::Tiny; 1 } ? "project\n" : "noproject\n"';
my $loaded = 'print $INC{"Undeclared.pm"} ? "leak\n" : "isolated\n"';

$app->run("exec", "--", "perl", @site, "-MUndeclared", "-e1");
isnt $app->exit_code, 0, "exec perl -MUndeclared fails";
like $app->stderr, qr/Can't locate Undeclared\.pm/;

$app->run("exec", "perl", @site, "-MTry::Tiny", "-e", $probe);
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\nproject\n", "exec perl -MTry::Tiny: the project's modules load";

my $perl = $^X;
$app->run("exec", $perl, @site, "-e", $probe);
is $app->stdout, "isolated\nproject\n", "a perl by path";

$app->run("run", @site, "-MUndeclared", "-e1");
isnt $app->exit_code, 0, "run -MUndeclared -e fails";
like $app->stderr, qr/Can't locate Undeclared\.pm/;

$app->run("run", @site, "-MTry::Tiny", "-e", $probe);
is $app->stdout, "isolated\nproject\n", "run -MTry::Tiny -e";

$app->write_file("app.pl", "$probe;\n");
$app->run("exec", "perl", @site, "-MUndeclared", "app.pl");
isnt $app->exit_code, 0, "exec perl -MUndeclared app.pl fails";
$app->run("run", "app.pl");
is $app->stdout, "isolated\nproject\n", "run app.pl";

# --: the command's switches still apply after bead's
$app->run("exec", "perl", @site, "--", "app.pl");
is $app->stdout, "isolated\nproject\n", "perl -- app.pl";

# taint: PERL5OPT and PERL5LIB are ignored, the command line isn't
$app->write_file("taint.pl", "#!/usr/bin/perl -T\n$probe;\n");
$app->run("run", "taint.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\nproject\n", "run a #! -T script: -T added, the project's libs as -I";
$app->run("exec", "perl", "-T", @site, "taint.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "isolated\nproject\n", "exec perl -T taint.pl";
$app->run("exec", "perl", "-T", @site, "-MUndeclared", "-e1");
isnt $app->exit_code, 0, "exec perl -T -MUndeclared fails";
$app->run("exec", "perl", "-wt", "-e", $probe);
is $app->stdout, "isolated\nproject\n", "-t in a cluster";

# prove -t on a #!perl -T test (from Carmel's t/mysetup.t, where carmel exec failed it with
# "Insecure dependency"): it runs, with the project's modules and site_perl off @INC
$app->write_file("taint.t", "#!perl -T\nuse Test::More;\nok \${^TAINT}, 'tainted';\nok eval { require Try::Tiny; 1 }, 'project';\nok !eval { require Undeclared; 1 }, 'isolated';\ndone_testing;\n");
$app->run("exec", "prove", "-v", @site, "-t", "taint.t");
is $app->exit_code, 0, "exec prove -t taint.t passes" or diag $app->stdout, $app->stderr;
like $app->stdout, qr/^ok 1 - tainted\nok 2 - project\nok 3 - isolated$/m or diag $app->stdout;
unlike $app->stderr, qr/Insecure dependency/;

# a perl the program starts gets PERL5OPT only: its `require` is isolated, but its own -M
# switches run before Bead::Isolate (a documented limit)
my $child = q{print `$^X -e 'print eval { require Try::Tiny; 1 } ? "child\n" : "nochild\n"'`};
$app->run("exec", "perl", "-e", $child);
is $app->stdout, "child\n", "a child perl sees the project";

# a script's own environment (--with): its hide list is the perl's; a module loaded with -M
# sees @INC already without them
{
    my $lib = Path::Tiny->tempdir;
    $lib->child("Probe.pm")->spew(q{package Probe; my %h = map { $_ => 1 } split /:/, $ENV{BEAD_HIDE_INC}; print((grep { $h{$_} } @INC) ? "site\n" : "isolated\n"); 1;} . "\n");
    my $s = cli();
    $s->run("run", "--with", "Try::Tiny", "-I$lib", "-MProbe", "-e", 'print "ok\n"');
    is $s->exit_code, 0 or diag $s->stderr;
    is $s->stdout, "isolated\nok\n", "run --with: -M modules load with site_perl already off \@INC";
}

# bead carmel exec: Carmel's runtime, untouched
my $carmel = cli();
$carmel->write_cpanfile("requires 'Try::Tiny';\n");
$carmel->run_ok("carmel", "install");
$carmel->run_ok("carmel", "exec", "perl", "-e", 'print $INC{"Bead/Isolate.pm"} ? "bead\n" : "carmel\n"');
is $carmel->stdout, "carmel\n", "bead carmel exec doesn't get Bead::Isolate";

done_testing;
