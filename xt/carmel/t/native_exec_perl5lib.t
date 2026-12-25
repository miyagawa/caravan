# bead: native exec/run leave the shell's PERL5LIB (a ~/perl5 local::lib) out, so a module the
# cpanfile doesn't declare can't load; BEAD_KEEP_PERL5LIB=1 keeps it. bead carmel exec appends
# it, as Carmel does.
use strict;
use Test::More;
use Path::Tiny;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();

# stands in for ~/perl5/lib/perl5
my $home = Path::Tiny->tempdir;
$home->child("lib/perl5")->mkpath;
$home->child("lib/perl5/Undeclared.pm")->spew("package Undeclared; 1;\n");
my $shell_lib = $home->child("lib/perl5")->stringify;

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd($bead, "install");
is $app->exit_code, 0 or diag $app->stderr;

my $probe = 'print eval { require Undeclared; 1 } ? "leak\n" : "isolated\n"; print eval { require Try::Tiny; 1 } ? "project\n" : "noproject\n"';
# a perl the program starts: its modules come from the PERL5LIB exec set
my $child = q{print `$^X -e 'print eval { require Try::Tiny; 1 } ? "child\n" : "nochild\n"'`};
$app->write_file("app.pl", "$probe;\n");

{
    local $ENV{PERL5LIB} = $shell_lib;
    local $ENV{BEAD_TRACE} = 1;

    $app->cmd($bead, "exec", "--", "perl", "-e", "$probe; $child");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "isolated\nproject\nchild\n", "exec: the shell's PERL5LIB is left out; child perls see the project";
    like $app->stderr, qr/dropped the shell's PERL5LIB=\Q$shell_lib\E/, "BEAD_TRACE says so";

    $app->cmd($bead, "run", "app.pl");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "isolated\nproject\n", "run app.pl";

    $app->cmd($bead, "exec", "--", "perl", "-e", 'print "$ENV{PERL5LIB}\n"');
    unlike $app->stdout, qr/\Q$shell_lib\E/, "not on the command's PERL5LIB";

    local $ENV{BEAD_KEEP_PERL5LIB} = 1;
    $app->cmd($bead, "exec", "--", "perl", "-e", $probe);
    is $app->stdout, "leak\nproject\n", "BEAD_KEEP_PERL5LIB=1 keeps it";
    unlike $app->stderr, qr/dropped the shell's PERL5LIB/;
}

{
    # without BEAD_TRACE, nothing is said
    local $ENV{PERL5LIB} = $shell_lib;
    $app->cmd($bead, "exec", "--", "perl", "-e", $probe);
    is $app->stdout, "isolated\nproject\n";
    unlike $app->stderr, qr/PERL5LIB/, "quiet without BEAD_TRACE";
}

# a script with its own cpanfile, outside a project
{
    my $dir = Path::Tiny->tempdir;
    $dir->child("s.pl")->spew("=begin cpanfile\n\nrequires 'Try::Tiny';\n\n=end cpanfile\n\n=cut\n\n$probe;\n");
    local $ENV{PERL5LIB} = $shell_lib;
    $app->cmd($bead, "run", $dir->child("s.pl")->stringify);
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "isolated\nproject\n", "script environment";
}

# bead carmel exec: appended after the project's, as Carmel does
my $carmel = cli();
$carmel->write_cpanfile("requires 'Try::Tiny';\n");
$carmel->run_ok("install");
{
    local $ENV{PERL5LIB} = $shell_lib;
    $carmel->run_ok("exec", "perl", "-e", $probe);
    is $carmel->stdout, "leak\nproject\n", "bead carmel exec keeps it";
}

done_testing;
