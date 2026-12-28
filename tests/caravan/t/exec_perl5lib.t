# caravan: caravan exec/run leave the shell's PERL5LIB (a ~/perl5 local::lib) out, so a module the
# cpanfile doesn't declare can't load; CARAVAN_KEEP_PERL5LIB=1 keeps it.
use strict;
use Test::More;
use Path::Tiny;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';



# stands in for ~/perl5/lib/perl5
my $home = Path::Tiny->tempdir;
$home->child("lib/perl5")->mkpath;
$home->child("lib/perl5/Undeclared.pm")->spew("package Undeclared; 1;\n");
my $shell_lib = $home->child("lib/perl5")->stringify;

my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->run("install");
is $app->exit_code, 0 or diag $app->stderr;

my $probe = 'print eval { require Undeclared; 1 } ? "leak\n" : "isolated\n"; print eval { require Try::Tiny; 1 } ? "project\n" : "noproject\n"';
# a perl the program starts: its modules come from the PERL5LIB exec set
my $child = q{print `$^X -e 'print eval { require Try::Tiny; 1 } ? "child\n" : "nochild\n"'`};
$app->write_file("app.pl", "$probe;\n");

{
    local $ENV{PERL5LIB} = $shell_lib;
    local $ENV{CARAVAN_TRACE} = 1;

    $app->run("exec", "--", "perl", "-e", "$probe; $child");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "isolated\nproject\nchild\n", "exec: the shell's PERL5LIB is left out; child perls see the project";
    like $app->stderr, qr/dropped the shell's PERL5LIB=\Q$shell_lib\E/, "CARAVAN_TRACE says so";

    $app->run("run", "app.pl");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "isolated\nproject\n", "run app.pl";

    $app->run("exec", "--", "perl", "-e", 'print "$ENV{PERL5LIB}\n"');
    unlike $app->stdout, qr/\Q$shell_lib\E/, "not on the command's PERL5LIB";

    local $ENV{CARAVAN_KEEP_PERL5LIB} = 1;
    $app->run("exec", "--", "perl", "-e", $probe);
    is $app->stdout, "leak\nproject\n", "CARAVAN_KEEP_PERL5LIB=1 keeps it";
    unlike $app->stderr, qr/dropped the shell's PERL5LIB/;
}

{
    # without CARAVAN_TRACE, nothing is said
    local $ENV{PERL5LIB} = $shell_lib;
    $app->run("exec", "--", "perl", "-e", $probe);
    is $app->stdout, "isolated\nproject\n";
    unlike $app->stderr, qr/PERL5LIB/, "quiet without CARAVAN_TRACE";
}

# a script with its own cpanfile, outside a project
{
    my $dir = Path::Tiny->tempdir;
    $dir->child("s.pl")->spew("=begin cpanfile\n\nrequires 'Try::Tiny';\n\n=end cpanfile\n\n=cut\n\n$probe;\n");
    local $ENV{PERL5LIB} = $shell_lib;
    $app->run("run", $dir->child("s.pl")->stringify);
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "isolated\nproject\n", "script environment";
}

done_testing;
