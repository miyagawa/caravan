use strict;
use Bead::Test::Cpanm;
site_perl_required();
use Test::More;

sub exit_code_is {
    my($command, $code) = @_;
    my($out, $err, $exit) = run @$command;
    is $exit >> 8, $code, "@$command";
};

exit_code_is [], 1;
exit_code_is ["--unknown-option"], 1;
exit_code_is ["--help"], 0;
exit_code_is ["Try::Tiny"], 0;
exit_code_is ["Try::Tiny"], 0;
exit_code_is ["Ghiberrish"], 1;

# an unknown option is warned about, and the install goes on without it
{
    my($out, $err, $exit) = run "--no-verbose", "Try::Tiny";
    is $exit >> 8, 0, "--no-verbose Try::Tiny";
    like $err, qr/^Unknown option: no-verbose$/m, "with Getopt::Long's warning";
}

done_testing;


